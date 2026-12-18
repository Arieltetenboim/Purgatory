use std::path::PathBuf;
use std::time::Instant;

use crate::backend::{ProcessBackend, SpawnSpec, StdProcessBackend};
use crate::config::{
    ANIMATION_LAB_PACKAGE, ANIMATION_LAB_STEM, AUTH_STEM, CLIENT_PACKAGE, CLIENT_STAGGER,
    CLIENT_STEM, DIRECTOR_STEM, LIFECYCLE_FAST, LIFECYCLE_IDLE, LISTEN_HOST, LISTEN_PORT, LOAD_BIN,
    LOAD_PACKAGE, LOAD_STEM, LOBBY_STEM, PROBE_RETRY, READY_TIMEOUT, RECOVERY_INTERVAL,
    SERVER_PACKAGE, SERVER_STEM, UI_LOG_DRAIN,
};
use crate::health::{HealthSource, StdHealthSource};
use crate::identity::CodeIdentity;
use crate::instance::WorkspaceLock;
use crate::job::{CommandOutcome, HubCommand, JobId, JobOp, JobPhase};
use crate::load::{
    LoadJob, LoadLastResult, LoadSpec, LoadState, classify_load_exit, load_argv,
    load_mode_extra_env, load_probe_compatible, resolve_last_finished_run,
};
use crate::log_buffer::{ActivityLog, IncomingLog, append_file_line, ensure_log_dir, stamp_line};
use crate::log_tail::FileTail;
use crate::metrics_series::{METRICS_SERIES_CAP, MetricsSeries, read_metrics_series};
use crate::paths::{WorkspacePaths, find_in_path};
use crate::process::{
    BuildReason, CheckStatus, ListenerDiag, ProcessLifetime, ProcessOrigin, ServerLaunchOptions,
    ServerState, TrackedProcess,
};
use crate::server_log::{ServerLogConsole, ServerLogSource};
use crate::settings::{BuildProfile, LogLevel};
use crate::validation::{
    ValidationJob, ValidationLastResult, ValidationLiveStatus, ValidationPaths, ValidationSpec,
    ValidationState, allocate_persist, classify_harness_exit, is_stale_binary_stderr,
    load_logs_root, merge_server_env, parse_print_server_env, read_capacity_live, read_live_status,
    read_pointer_dir, read_run_summary, rv_stamp, validation_argv,
};
use crate::world::{
    DIRECTOR_PORT, LOBBY_PORT, WorldLaunchContext, WorldRuntime, WorldServiceKey, WorldServiceView,
    WorldTopology,
};

pub type LiveHubSession = HubSession<StdProcessBackend, StdHealthSource>;

pub struct HubSession<B: ProcessBackend, H: HealthSource> {
    pub(crate) paths: WorkspacePaths,
    pub(crate) backend: B,
    pub(crate) health: H,
    cargo_path: Option<PathBuf>,
    identity: CodeIdentity,
    incoming: IncomingLog,
    pub(crate) activity: ActivityLog,
    pub(crate) state: ServerState,
    pub(crate) tracked: Option<TrackedProcess>,
    pub(crate) last_failure: Option<String>,
    pub(crate) job: JobPhase,
    next_job_id: JobId,
    pub(crate) build: Option<BuildSlot>,
    pub(crate) probe_pid: Option<u32>,
    pub(crate) probe_job_id: Option<JobId>,
    verify_started_at: Option<Instant>,
    probe_next_at: Instant,
    probe_logged_start: bool,
    probe_logged_fail: bool,
    probe_prep_attempted: bool,
    restart_after_stop: bool,
    pub(crate) connection: CheckStatus,
    connection_reason: String,
    pub(crate) metrics_ok: bool,
    /// True once metrics have successfully passed while this server session was tracked.
    /// Degraded is only for loss of metrics that had been passing (PARITY Ready semantics).
    metrics_seen_ok: bool,
    pub(crate) listener: ListenerDiag,
    last_recovery: Option<Instant>,
    next_lifecycle_at: Instant,
    seen_alive: bool,
    #[allow(dead_code)]
    lock: Option<WorkspaceLock>,
    pub(crate) validation: Option<ValidationJob>,
    pub(crate) load: Option<LoadJob>,
    server_launch: ServerLaunchOptions,
    validation_restart_after_stop: bool,
    load_restart_after_stop: bool,
    server_log: ServerLogConsole,
    client_log: FileTail,
    load_log: FileTail,
    clients: Vec<TrackedProcess>,
    pending_clients: u32,
    multiplayer_test: bool,
    multiplayer_grant: Option<String>,
    pending_lobby_client: bool,
    lobby_client_launch: bool,
    pending_animation_lab: bool,
    client_serial: u32,
    client_stagger_until: Instant,
    last_client_live: usize,
    log_level: LogLevel,
    /// Hub-launched Phase 7.8 gate process. While alive, Hub must not adopt/probe/control
    /// capacity-ladder servers (those are gate-owned). Cleared when the process exits.
    phase78_gate_pid: Option<u32>,
    database_pid: Option<u32>,
    database_status: String,
    database_detail: String,
    database_follow_status: bool,
    database_shutdown_deadline: Option<Instant>,
    database_reset_confirm: Option<String>,
    database_shutdown_log_offset: u64,
    database_shutdown_pid: Option<u32>,
    local_database: Option<purgatory_persistence::LocalDatabaseConfig>,
    database_config_error: Option<String>,
    database_reset_admin_password: Option<String>,
    /// Administrator password held only so Hub logs can redact it. Cleared when the
    /// Create or Reset operation ends. Never written to the local configuration file.
    database_admin_secret: Option<String>,
    /// Per-launch DEV_ADMIN secret for the server this Hub started (ADR-0085).
    /// Regenerated on every server start; `None` until the first start.
    dev_admin_token: Option<purgatory_common::DevAdminToken>,
    world: WorldRuntime,
    /// Last StartServer/StartWorld cargo included the load package; skip mtime-only probe rebuild.
    probe_co_built_with_server: bool,
    /// Intentional Stop/Kill All identities ignored by recovery until they disappear.
    suppressed_recovery: Vec<SuppressedRecovery>,
}

pub(crate) struct BuildSlot {
    pub pid: u32,
    pub job_id: JobId,
    pub reason: BuildReason,
    /// Packages requested for this cargo invocation (for joint-build freshness).
    pub packages: Vec<String>,
}

#[derive(Clone, Debug)]
struct SuppressedRecovery {
    pid: u32,
    start_time_secs: u64,
}

/// One Hub-tracked local game client process.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HubClientView {
    pub index: u32,
    pub pid: u32,
    pub origin: ProcessOrigin,
    pub exe_path: String,
    /// `Running`, `Stopped`, or `Failed`. Starting clients are the queue, not a row.
    pub state: String,
}

pub struct HubSnapshot {
    pub identity: String,
    pub server_state: ServerState,
    pub process_alive: bool,
    pub process_origin: Option<ProcessOrigin>,
    pub pid: Option<u32>,
    pub health: CheckStatus,
    pub connection: CheckStatus,
    /// Compact probe/connection failure detail (empty when none).
    pub connection_reason: String,
    pub listener: ListenerDiag,
    pub job: JobPhase,
    pub last_failure: Option<String>,
    pub endpoint: String,
    pub build_line: String,
    pub can_start: bool,
    pub can_stop: bool,
    pub can_restart: bool,
    pub log_lines: Vec<String>,
    pub cargo_found: bool,
    pub phase: String,
    pub workspace: String,
    pub build_profile: String,
    pub log_dir: String,
    pub validation: ValidationState,
    pub validation_reason: Option<String>,
    pub can_start_validation: bool,
    pub can_stop_validation: bool,
    pub validation_live: ValidationLiveStatus,
    pub validation_last: ValidationLastResult,
    pub validation_active_label: Option<String>,
    pub validation_metrics: MetricsSeries,
    pub validation_capacity: purgatory_common::CapacityLiveSnapshot,
    pub server_log_lines: Vec<String>,
    /// Server Log source selector labels (Single = Server; Multi = All + services).
    pub server_log_sources: Vec<(ServerLogSource, String)>,
    pub server_log_selected: ServerLogSource,
    pub load: LoadState,
    pub load_reason: Option<String>,
    pub can_start_load: bool,
    pub can_stop_load: bool,
    pub load_live: ValidationLiveStatus,
    pub load_last: LoadLastResult,
    pub load_active_label: Option<String>,
    pub load_metrics: MetricsSeries,
    pub load_capacity: purgatory_common::CapacityLiveSnapshot,
    pub load_log_lines: Vec<String>,
    pub client_count: usize,
    pub pending_clients: u32,
    pub can_request_clients: bool,
    pub can_stop_clients: bool,
    /// Independently tracked local client processes (not gameplay sessions).
    pub clients: Vec<HubClientView>,
    pub client_log_lines: Vec<String>,
    pub log_level: LogLevel,
    /// True while a Hub-launched Phase 7.8 gate process is still alive.
    pub phase78_gate_active: bool,
    /// Latest Phase 7.8 gate summary artifact (read-only; not recomputed).
    pub phase78_gate: crate::phase78::Phase78GateBrief,
    /// Pinned local development database. Reset only accepts this exact name.
    pub database_name: String,
    /// `missing`, `ready`, `error`, or `unknown`.
    pub database_status: String,
    pub database_detail: String,
    pub database_busy: bool,
    /// Token for the DEV_ADMIN plane of the server this Hub launched. `None`
    /// for an adopted server, whose token the Hub never saw. `Debug` redacts it.
    pub dev_admin_token: Option<purgatory_common::DevAdminToken>,
    pub world_topology: WorldTopology,
    pub world_channels: u32,
    pub world_capacity: u32,
    pub world_config_locked: bool,
    pub world_services: Vec<WorldServiceView>,
    /// Developer Hub exception. Ordinary launches stay single-instance.
    pub multiplayer_test_mode: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ShutdownVerdict {
    Clean,
    Failed,
}

/// A clean shutdown is a drained line for this process with zero save failures.
/// Lines from an earlier run, a different pid, or a non-zero failure count do
/// not authorize Reset.
fn current_shutdown_verdict(tail: &str, pid: u32) -> Option<ShutdownVerdict> {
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
        Some(ShutdownVerdict::Failed)
    } else if clean {
        Some(ShutdownVerdict::Clean)
    } else {
        None
    }
}

fn read_log_tail(path: &std::path::Path, offset: u64) -> String {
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

impl LiveHubSession {
    pub fn open() -> Result<Self, String> {
        let paths = WorkspacePaths::detect()?;
        Self::open_at(paths, Instant::now())
    }

    pub fn open_at(paths: WorkspacePaths, now: Instant) -> Result<Self, String> {
        HubSession::new(
            paths,
            StdProcessBackend::new(),
            StdHealthSource::new(),
            find_in_path("cargo"),
            now,
        )
    }
}

/// How many clients this request may queue.
/// Ordinary mode is one machine-wide client. Test mode is four slots.
pub(crate) fn accepted_client_launches(test_mode: bool, occupied: u32, requested: u32) -> u32 {
    let requested = requested.clamp(1, 4);
    if !test_mode {
        if occupied > 0 { 0 } else { 1 }
    } else {
        let room = 4u32.saturating_sub(occupied.min(4));
        requested.min(room)
    }
}

fn new_multiplayer_grant() -> String {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    use std::time::{SystemTime, UNIX_EPOCH};
    let mut hasher = DefaultHasher::new();
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos())
        .unwrap_or(0)
        .hash(&mut hasher);
    std::process::id().hash(&mut hasher);
    let first = hasher.finish();
    first.wrapping_mul(0x9E37_79B9_7F4A_7C15).hash(&mut hasher);
    format!("{first:016x}{:016x}", hasher.finish())
}

impl<B: ProcessBackend, H: HealthSource> HubSession<B, H> {
    pub fn new(
        paths: WorkspacePaths,
        backend: B,
        health: H,
        cargo_path: Option<PathBuf>,
        now: Instant,
    ) -> Result<Self, String> {
        ensure_log_dir(&paths.dev_log_dir())?;
        let (local_database, database_config_error) = load_local_database(&paths.root);
        let lock = Some(WorkspaceLock::acquire(&paths)?);
        let identity = CodeIdentity::load(&paths);
        let server_log = ServerLogConsole::new(paths.dev_log_dir());
        let client_log = FileTail::new(paths.dev_log_dir().join("client.log"), "client");
        let load_log = FileTail::new(paths.dev_log_dir().join("load.log"), "load");
        let world = WorldRuntime::load(&paths.dev_log_dir());
        let mut session = Self {
            paths,
            backend,
            health,
            cargo_path,
            identity,
            incoming: IncomingLog::new(),
            activity: ActivityLog::new(),
            state: ServerState::Stopped,
            tracked: None,
            last_failure: None,
            job: JobPhase::Idle,
            next_job_id: JobId(1),
            build: None,
            probe_pid: None,
            probe_job_id: None,
            verify_started_at: None,
            probe_next_at: now,
            probe_logged_start: false,
            probe_logged_fail: false,
            probe_prep_attempted: false,
            restart_after_stop: false,
            connection: CheckStatus::Unknown,
            connection_reason: String::new(),
            metrics_ok: false,
            metrics_seen_ok: false,
            listener: ListenerDiag::Unknown,
            last_recovery: None,
            next_lifecycle_at: now,
            seen_alive: false,
            lock,
            validation: None,
            load: None,
            server_launch: ServerLaunchOptions::default(),
            dev_admin_token: None,
            validation_restart_after_stop: false,
            load_restart_after_stop: false,
            server_log,
            client_log,
            load_log,
            clients: Vec::new(),
            pending_clients: 0,
            multiplayer_test: false,
            multiplayer_grant: None,
            pending_lobby_client: false,
            lobby_client_launch: false,
            pending_animation_lab: false,
            client_serial: 0,
            client_stagger_until: now,
            last_client_live: 0,
            log_level: LogLevel::Default,
            phase78_gate_pid: None,
            database_pid: None,
            database_status: "unknown".to_string(),
            database_detail: String::new(),
            database_follow_status: false,
            database_shutdown_deadline: None,
            database_reset_confirm: None,
            database_shutdown_log_offset: 0,
            database_shutdown_pid: None,
            local_database,
            database_config_error,
            database_reset_admin_password: None,
            database_admin_secret: None,
            world,
            probe_co_built_with_server: false,
            suppressed_recovery: Vec::new(),
        };
        if let Some(err) = session.database_config_error.clone() {
            session.log_hub(&err);
        } else {
            session.log_hub("Loaded local database configuration from config/local/database.env");
        }
        session.log_hub(&format!("---- {} ----", session.identity.display()));
        if let Some(warning) = session.world.take_config_warning() {
            session.log_hub(&warning);
        }
        if session.world.prefers_multi() {
            let ctx = session.world_context();
            session.world.reattach(&mut session.backend, &ctx);
            if session.world.drives() {
                let state = session.world.aggregate_state();
                session.set_state(state, None);
            }
            for line in session.world.take_logs() {
                session.log_hub(&line);
            }
        } else {
            session.startup_recovery(now);
        }
        session.adopt_clients_on_startup();
        Ok(session)
    }

    pub fn paths(&self) -> &WorkspacePaths {
        &self.paths
    }

    pub fn identity(&self) -> &crate::identity::CodeIdentity {
        &self.identity
    }

    pub fn command(&mut self, cmd: HubCommand, now: Instant) -> CommandOutcome {
        match cmd {
            HubCommand::Start => {
                self.probe_prep_attempted = false;
                if self.world.prefers_multi() {
                    self.request_start_world(now)
                } else {
                    self.request_start(now)
                }
            }
            HubCommand::Stop => {
                if self.world.prefers_multi() {
                    self.request_stop_world(now)
                } else {
                    self.request_stop(now, true)
                }
            }
            HubCommand::Restart => {
                self.probe_prep_attempted = false;
                if self.world.prefers_multi() {
                    self.request_restart_world(now)
                } else {
                    self.request_restart(now)
                }
            }
            HubCommand::StartValidation { spec } => self.request_start_validation(spec, now),
            HubCommand::StopValidation => self.request_stop_validation(now),
            HubCommand::StartLoad { spec } => self.request_start_load(spec, now),
            HubCommand::StopLoad => self.request_stop_load(now),
            HubCommand::AnalyzeLastRun => self.request_analyze_last_run(),
            HubCommand::OpenLoadLogs => self.request_open_load_logs(),
            HubCommand::OpenLastReport => self.request_open_last_report(),
            HubCommand::RequestClients { count } => self.request_clients(count, now),
            HubCommand::SetMultiplayerTest { enabled } => self.set_multiplayer_test(enabled),
            HubCommand::RequestLobbyFrontend => self.request_lobby_frontend(now),
            HubCommand::StopClient { pid } => self.request_stop_client(pid),
            HubCommand::StopClients => self.request_stop_clients(),
            HubCommand::QualityGate => self.request_quality_gate(),
            HubCommand::LaunchAnimationLab => self.request_launch_animation_lab(now),
            HubCommand::Phase78Gate => self.request_phase78_gate(),
            HubCommand::Rebuild => self.request_rebuild(now),
            HubCommand::KillAll => self.request_kill_all(now),
            HubCommand::SetBuildProfile { profile } => self.set_build_profile(profile),
            HubCommand::SetLogLevel { level } => self.set_log_level(level),
            HubCommand::ClearActivityLog => {
                self.activity.clear();
                CommandOutcome::Accepted
            }
            HubCommand::ClearServerLog => {
                self.server_log.clear_view();
                CommandOutcome::Accepted
            }
            HubCommand::SetServerLogSource { source } => {
                self.server_log.set_selected(source);
                CommandOutcome::Accepted
            }
            HubCommand::OpenServerLog => {
                open_explorer(&self.server_log.open_path(self.world.config().topology));
                CommandOutcome::Accepted
            }
            HubCommand::ClearClientLog => {
                self.client_log.clear_view();
                CommandOutcome::Accepted
            }
            HubCommand::DatabaseStatus => self.request_database_status(),
            HubCommand::DatabaseCreate {
                user,
                admin_password,
            } => self.request_database_create(user, admin_password),
            HubCommand::DatabaseReset {
                confirm,
                admin_password,
            } => self.request_database_reset(confirm, admin_password, now),
            HubCommand::DatabaseAddUser { user } => self.request_database_add_user(user),
            HubCommand::SetWorldLaunch {
                topology,
                channels,
                capacity,
            } => self.set_world_launch(topology, channels, capacity),
            HubCommand::RestartWorldService { key } => self.restart_world_service(key),
            HubCommand::StopWorldService { key } => self.stop_world_service(key),
            HubCommand::ClearWorldServiceDiagnostic { key } => {
                self.world.clear_detail(key);
                for line in self.world.take_logs() {
                    self.log_hub(&line);
                }
                CommandOutcome::Accepted
            }
            HubCommand::ClearLoadLog => {
                self.load_log.clear_view();
                CommandOutcome::Accepted
            }
        }
    }

    pub fn tick(&mut self, now: Instant) {
        self.poll_database(now);
        let pending = self.incoming.drain(UI_LOG_DRAIN);
        for (name, line) in pending {
            if name == "probe" {
                continue;
            }
            let line = self.redact_secrets(&line);
            self.activity.push(stamp_line(&format!("{name} | {line}")));
        }
        let topology = self.world.config().topology;
        let service_keys: Vec<_> = self.world.views().iter().map(|view| view.key).collect();
        self.server_log.sync_topology(topology, &service_keys);
        self.server_log.poll();
        self.client_log.poll();
        self.load_log.poll();
        if now < self.next_lifecycle_at {
            return;
        }
        self.run_lifecycle(now);
        let fast = self.wants_fast_poll();
        self.next_lifecycle_at = now + if fast { LIFECYCLE_FAST } else { LIFECYCLE_IDLE };
    }

    pub fn snapshot(&mut self, _now: Instant) -> HubSnapshot {
        let alive = self.server_alive();
        let health = if self.metrics_ok {
            CheckStatus::Pass
        } else if self.state == ServerState::Stopped {
            CheckStatus::Unknown
        } else {
            CheckStatus::Fail
        };
        let freshness = if self.probe_co_built_with_server {
            "probe freshness verified with last server build"
        } else if self.build.is_some() {
            "build in progress"
        } else {
            "probe freshness not jointly verified"
        };
        let mut build_line = format!(
            "Build:  {} · project v{} · {}",
            self.paths.profile.as_str(),
            self.identity.version,
            freshness
        );
        if let Some(b) = &self.build {
            build_line = format!(
                "Build:  {}  ({}) · project v{} · {}",
                self.paths.profile.as_str(),
                b.reason.as_str(),
                self.identity.version,
                freshness
            );
        }
        self.prune_clients();
        let (live, last, validation_metrics) = self.observe_validation();
        let (load_live, load_metrics) = self.observe_load_presentation();
        let load_last = self.observe_load_last();
        let load_root = load_logs_root(&self.paths.root);
        let current = read_pointer_dir(&load_root, "current_run.txt");
        let validation_capacity = if self.validation_is_active() {
            current
                .as_ref()
                .map(|d| read_capacity_live(d))
                .unwrap_or_default()
        } else {
            last.dir
                .as_ref()
                .map(|d| read_capacity_live(d))
                .unwrap_or_default()
        };
        let load_capacity = if self.load_is_active() {
            current
                .as_ref()
                .map(|d| read_capacity_live(d))
                .unwrap_or_default()
        } else {
            load_last
                .dir
                .as_ref()
                .map(|d| read_capacity_live(d))
                .unwrap_or_default()
        };
        let validation_active_label = self.validation.as_ref().map(|v| {
            let dur = v
                .spec
                .duration
                .map(|d| d.as_cli().to_string())
                .unwrap_or_else(|| "preset default".to_string());
            format!(
                "preset={}  duration={}  seed={}",
                v.spec.preset.as_str(),
                dur,
                v.spec.seed
            )
        });
        let load_active_label = self.load.as_ref().map(|j| {
            format!(
                "count={}  profile={}  scenario={}  duration={}  seed={}",
                j.spec.count,
                j.spec.profile.as_str(),
                j.spec.scenario.as_str(),
                j.spec.duration.as_cli(),
                j.spec.seed
            )
        });
        let log_lines = self.redact_many(self.activity.view_lines());
        let topology = self.world.config().topology;
        let service_keys: Vec<_> = self.world.views().iter().map(|view| view.key).collect();
        self.server_log.sync_topology(topology, &service_keys);
        let server_log_lines = self.redact_many(self.server_log.view_lines(topology));
        let server_log_sources = self
            .server_log
            .source_choices(topology)
            .into_iter()
            .map(|source| (source, source.label()))
            .collect();
        let server_log_selected = self.server_log.selected();
        let load_log_lines = self.redact_many(self.load_log.view_lines());
        let client_log_lines = self.redact_many(self.client_log.view_lines());
        let last_failure = if matches!(self.state, ServerState::Failed | ServerState::Degraded) {
            self.last_failure
                .as_deref()
                .map(|reason| self.redact_secrets(reason))
        } else {
            None
        };
        HubSnapshot {
            identity: self.identity.display(),
            server_state: self.state,
            process_alive: alive,
            process_origin: self.tracked.as_ref().map(|t| t.origin),
            pid: self.tracked.as_ref().map(|t| t.pid),
            health,
            connection: if self.state == ServerState::Stopped {
                CheckStatus::Unknown
            } else {
                self.connection
            },
            connection_reason: self.connection_reason.clone(),
            listener: self.listener,
            job: self.job,
            last_failure,
            endpoint: if self.world.prefers_multi() {
                format!("{LISTEN_HOST}:{DIRECTOR_PORT}")
            } else {
                format!("{LISTEN_HOST}:{LISTEN_PORT}")
            },
            build_line,
            can_start: self.cargo_path.is_some()
                && self.database_admits_gameplay()
                && if self.world.prefers_multi() {
                    self.world.can_start()
                } else {
                    self.state == ServerState::Stopped
                        || (self.state == ServerState::Failed && !alive)
                },
            can_stop: if self.world.prefers_multi() {
                self.world.can_stop()
            } else {
                self.state != ServerState::Stopped || alive
            },
            can_restart: self.cargo_path.is_some()
                && (!self.world.prefers_multi() || self.database_admits_gameplay()),
            log_lines,
            cargo_found: self.cargo_path.is_some(),
            phase: self.identity.phase.clone(),
            workspace: self.paths.root.display().to_string(),
            build_profile: self.paths.profile.as_str().to_string(),
            log_dir: self.paths.dev_log_dir().display().to_string(),
            validation: self.validation_phase(),
            validation_reason: self.validation.as_ref().and_then(|v| v.reason.clone()),
            can_start_validation: self.can_start_validation(),
            can_stop_validation: self.validation_is_active(),
            validation_live: live,
            validation_last: last,
            validation_active_label,
            validation_metrics,
            validation_capacity,
            server_log_lines,
            server_log_sources,
            server_log_selected,
            load: self.load_phase(),
            load_reason: self.load.as_ref().and_then(|v| v.reason.clone()),
            can_start_load: self.can_start_load(),
            can_stop_load: self.load_is_active(),
            load_live,
            load_last,
            load_active_label,
            load_metrics,
            load_capacity,
            load_log_lines,
            client_count: self.clients.len(),
            pending_clients: self.pending_clients,
            can_request_clients: self.cargo_path.is_some(),
            can_stop_clients: !self.clients.is_empty()
                || self.pending_clients > 0
                || !self
                    .backend
                    .discover_workspace(CLIENT_STEM, &self.paths.target_prefix())
                    .is_empty(),
            clients: self
                .clients
                .iter()
                .map(|tracked| HubClientView {
                    index: tracked.slot,
                    pid: tracked.pid,
                    origin: tracked.origin,
                    state: if tracked.stopped {
                        "Stopped".to_string()
                    } else {
                        "Running".to_string()
                    },
                    exe_path: tracked.exe_path.display().to_string(),
                })
                .collect(),
            client_log_lines,
            log_level: self.log_level,
            phase78_gate_active: self.phase78_gate_pid.is_some(),
            phase78_gate: crate::phase78::read_latest_phase78_gate(&self.paths.root),
            database_name: "Purgatory_dev".to_string(),
            database_status: self.database_status.clone(),
            database_detail: self.redact_secrets(&self.database_detail),
            database_busy: self.database_pid.is_some() || self.database_shutdown_deadline.is_some(),
            dev_admin_token: self.dev_admin_token.clone(),
            world_topology: self.world.config().topology,
            world_channels: self.world.config().channels,
            world_capacity: self.world.config().capacity,
            world_config_locked: self.world.config_locked(),
            world_services: self.world.views(),
            multiplayer_test_mode: self.multiplayer_test,
        }
    }

    pub fn incoming_pending(&self) -> usize {
        self.incoming.pending_count()
    }

    fn wants_fast_poll(&self) -> bool {
        matches!(
            self.state,
            ServerState::Building
                | ServerState::Starting
                | ServerState::Verifying
                | ServerState::Stopping
        ) || self.build.is_some()
            || self.incoming.pending_count() > 0
            || self.validation_is_active()
            || self.load_is_active()
            || self.pending_clients > 0
            || self.phase78_gate_pid.is_some()
            || self.database_pid.is_some()
            || self.database_shutdown_deadline.is_some()
            || self.world.drives()
    }

    fn alloc_job(&mut self) -> JobId {
        let id = self.next_job_id;
        self.next_job_id = id.next();
        id
    }

    fn set_running(&mut self, id: JobId, op: JobOp) {
        self.job = JobPhase::Running { id, op };
    }

    fn clear_job(&mut self) {
        self.job = JobPhase::Idle;
    }

    fn job_id(&self) -> Option<JobId> {
        self.job.running_id()
    }

    pub(crate) fn log_hub(&mut self, msg: &str) {
        let msg = self.redact_secrets(msg);
        let line = stamp_line(&msg);
        self.activity.push(line.clone());
        let _ = append_file_line(&self.paths.dev_log_dir(), "launcher.log", &line);
    }

    fn set_state(&mut self, next: ServerState, reason: Option<&str>) {
        if let Some(r) = reason {
            self.last_failure = Some(r.to_string());
        }
        let prev = self.state;
        self.state = next;
        if prev != next {
            match reason {
                Some(r) => self.log_hub(&format!(
                    "Server {} -> {}: {r}",
                    prev.as_str(),
                    next.as_str()
                )),
                None => self.log_hub(&format!("Server {} -> {}", prev.as_str(), next.as_str())),
            }
        }
    }

    fn child_env(&self) -> Vec<(String, String)> {
        let mut env = vec![("RUST_BACKTRACE".to_string(), "1".to_string())];
        env.extend(self.log_level.child_env());
        env
    }

    pub(crate) fn server_alive(&mut self) -> bool {
        let Some(tracked) = self.tracked.clone() else {
            return false;
        };
        let alive = match tracked.origin {
            ProcessOrigin::Spawned => self.backend.is_alive(tracked.pid),
            ProcessOrigin::Adopted => self
                .backend
                .discover_workspace(SERVER_STEM, &self.paths.target_prefix())
                .iter()
                .any(|d| d.pid == tracked.pid && exe_paths_match(&d.exe_path, &tracked.exe_path)),
        };
        if alive {
            self.seen_alive = true;
        }
        alive
    }

    fn request_start(&mut self, now: Instant) -> CommandOutcome {
        if let Some(reason) = self.database_config_error.clone() {
            self.log_hub(&format!("Start refused: {reason}"));
            return CommandOutcome::Ignored;
        }
        if !self.database_admits_gameplay() {
            self.log_hub("Start refused until the local database is Ready");
            return CommandOutcome::Ignored;
        }
        if !self.validation_is_active() && !self.load_is_active() {
            self.server_launch.extra_env.clear();
        }
        let Some(cargo) = self.cargo_path.clone() else {
            self.log_hub("cargo is not on PATH");
            return CommandOutcome::Ignored;
        };
        if self.server_alive() {
            self.log_hub("Server already running");
            return CommandOutcome::Ignored;
        }
        if self.job.blocks_start() || (self.state == ServerState::Building && self.build.is_some())
        {
            self.log_hub("Server build already in progress");
            return CommandOutcome::Ignored;
        }
        let id = self.alloc_job();
        self.set_running(id, JobOp::Build);
        self.set_state(ServerState::Building, None);
        // Build load alongside server so readiness --probe matches the server wire format.
        if !self.start_build(
            cargo,
            &[SERVER_PACKAGE, LOAD_PACKAGE],
            BuildReason::StartServer,
            id,
            now,
        ) {
            self.set_state(
                ServerState::Failed,
                Some(&format!(
                    "could not start cargo ({})",
                    self.cargo_path
                        .as_ref()
                        .map(|p| p.display().to_string())
                        .unwrap_or_default()
                )),
            );
            self.clear_job();
            CommandOutcome::Ignored
        } else {
            CommandOutcome::Accepted
        }
    }

    fn request_restart(&mut self, now: Instant) -> CommandOutcome {
        self.restart_after_stop = true;
        if self.server_alive() || self.state == ServerState::Building {
            self.request_stop(now, false);
            self.restart_after_stop = true;
            return CommandOutcome::Accepted;
        }
        self.restart_after_stop = false;
        self.request_start(now)
    }

    fn request_stop(&mut self, now: Instant, _clear_load_queue: bool) -> CommandOutcome {
        self.abort_validation(
            ValidationState::Cancelled,
            "server stop cleared Runtime Validation",
        );
        self.abort_load(LoadState::Cancelled, "server stop cleared Load Test");
        let id = self.alloc_job();
        self.set_running(id, JobOp::Stop);
        self.stop_probe();
        let was_building = self.state == ServerState::Building;
        if let Some(build) = self.build.take() {
            self.backend.kill_tree(build.pid);
        }
        if self.phase78_gate_owns_ladder() {
            // Gate owns ladder servers: never discover-kill them. Only stop a Hub-spawned server.
            if self.server_alive() {
                if self
                    .tracked
                    .as_ref()
                    .is_some_and(|t| t.origin == ProcessOrigin::Spawned)
                {
                    self.set_state(ServerState::Stopping, None);
                    if let Some(t) = &self.tracked {
                        let pid = t.pid;
                        self.remember_intentional_stop(pid);
                        self.backend.kill_tree(pid);
                    }
                    return CommandOutcome::Accepted;
                }
                self.release_adopted_server_for_phase78_gate();
            }
            self.clear_tracked_server();
            self.set_state(ServerState::Stopped, None);
            self.reset_health();
            self.clear_job();
            self.log_hub(
                "Stop ignored ladder servers while Phase 7.8 gate owns the capacity ladder",
            );
            return CommandOutcome::Accepted;
        }
        if self.server_alive() {
            self.set_state(ServerState::Stopping, None);
            if let Some(t) = &self.tracked {
                let pid = t.pid;
                self.remember_intentional_stop(pid);
                self.backend.kill_tree(pid);
            }
            return CommandOutcome::Accepted;
        }
        let discovered = self.workspace_game_servers();
        let killed = discovered.len();
        for d in discovered {
            self.remember_intentional_stop(d.pid);
            self.backend.kill_tree(d.pid);
        }
        if killed == 0 && !was_building {
            self.clear_tracked_server();
            self.set_state(ServerState::Stopped, None);
            self.reset_health();
            self.clear_job();
            self.log_hub("Server is not running");
            return CommandOutcome::Accepted;
        }
        self.set_state(ServerState::Stopping, None);
        let _ = now;
        CommandOutcome::Accepted
    }

    fn validation_phase(&self) -> ValidationState {
        self.validation
            .as_ref()
            .map(|v| v.phase)
            .unwrap_or(ValidationState::Idle)
    }

    fn validation_is_active(&self) -> bool {
        self.validation
            .as_ref()
            .is_some_and(|v| v.phase.is_active())
    }

    fn can_start_validation(&self) -> bool {
        self.cargo_path.is_some()
            && self.state == ServerState::Ready
            && !self.validation_is_active()
            && !self.load_is_active()
            && !self.job.blocks_start()
    }

    fn observe_validation(&self) -> (ValidationLiveStatus, ValidationLastResult, MetricsSeries) {
        let load_root = load_logs_root(&self.paths.root);
        let current = read_pointer_dir(&load_root, "current_run.txt");
        let live = if self.validation.as_ref().is_some_and(|v| {
            matches!(
                v.phase,
                ValidationState::Running | ValidationState::WaitingForReady
            )
        }) {
            current
                .as_ref()
                .map(|dir| read_live_status(dir))
                .unwrap_or_default()
        } else {
            ValidationLiveStatus::default()
        };
        let last_dir = read_pointer_dir(&load_root, "last_runtime_validation.txt")
            .or_else(|| read_pointer_dir(&load_root, "last_finished.txt"));
        let outcome = self.validation.as_ref().and_then(|v| {
            if v.phase.is_active() || v.phase == ValidationState::Idle {
                None
            } else {
                Some(v.phase)
            }
        });
        let summary = last_dir
            .as_ref()
            .map(|d| read_run_summary(d))
            .unwrap_or_default();
        let metrics_dir = if self.validation_is_active() {
            current.or(last_dir.clone())
        } else {
            last_dir.clone()
        };
        let metrics = metrics_dir
            .as_ref()
            .map(|d| read_metrics_series(d, METRICS_SERIES_CAP))
            .unwrap_or_default();
        (
            live,
            ValidationLastResult {
                outcome,
                dir: last_dir,
                summary,
            },
            metrics,
        )
    }

    fn observe_load_presentation(&self) -> (ValidationLiveStatus, MetricsSeries) {
        let load_root = load_logs_root(&self.paths.root);
        let current = read_pointer_dir(&load_root, "current_run.txt");
        let live = if self.load_is_active() {
            current
                .as_ref()
                .map(|dir| read_live_status(dir))
                .unwrap_or_default()
        } else {
            ValidationLiveStatus::default()
        };
        let last = resolve_last_finished_run(&self.paths.root, self.load_is_active());
        let metrics_dir = if self.load_is_active() {
            current.or(last)
        } else {
            last
        };
        let metrics = metrics_dir
            .as_ref()
            .map(|d| read_metrics_series(d, METRICS_SERIES_CAP))
            .unwrap_or_default();
        (live, metrics)
    }

    fn set_validation_phase(&mut self, phase: ValidationState) {
        if let Some(job) = &mut self.validation {
            job.phase = phase;
        }
    }

    fn finish_validation(&mut self, phase: ValidationState, reason: Option<String>) {
        if let Some(job) = &mut self.validation {
            job.phase = phase;
            job.reason = reason;
            job.harness_pid = None;
        }
        if matches!(
            self.job,
            JobPhase::Running {
                op: JobOp::Validate,
                ..
            } | JobPhase::Cancelling {
                op: JobOp::Validate,
                ..
            }
        ) {
            self.clear_job();
        }
    }

    fn abort_validation(&mut self, phase: ValidationState, reason: &str) {
        if !self.validation_is_active() {
            return;
        }
        if let Some(pid) = self.validation.as_ref().and_then(|v| v.harness_pid) {
            self.backend.kill_tree(pid);
        }
        if self
            .build
            .as_ref()
            .is_some_and(|b| b.reason == BuildReason::ValidatePrep)
            && let Some(build) = self.build.take()
        {
            self.backend.kill_tree(build.pid);
        }
        self.validation_restart_after_stop = false;
        self.log_hub(reason);
        self.finish_validation(phase, Some(reason.to_string()));
    }

    fn request_start_validation(&mut self, spec: ValidationSpec, now: Instant) -> CommandOutcome {
        if self.world.prefers_multi() {
            self.log_hub("Runtime Validation uses the single-server launch");
            return CommandOutcome::Ignored;
        }
        if self.state != ServerState::Ready {
            self.log_hub("Runtime Validation requires Server Ready");
            return CommandOutcome::Ignored;
        }
        if self.validation_is_active() {
            self.log_hub("Runtime Validation already running");
            return CommandOutcome::Ignored;
        }
        if self.load_is_active() {
            self.log_hub("Refuse: Load Test already running");
            return CommandOutcome::Ignored;
        }
        if !self
            .backend
            .discover_workspace(LOAD_STEM, &self.paths.target_prefix())
            .is_empty()
        {
            self.log_hub("Refuse: purgatory-load already running in this workspace");
            return CommandOutcome::Ignored;
        }
        let Some(cargo) = self.cargo_path.clone() else {
            self.log_hub("cargo is not on PATH");
            return CommandOutcome::Ignored;
        };
        let spec = spec.normalized();
        let stamp = rv_stamp();
        let persist_root = allocate_persist(&self.paths.root, &stamp);
        if let Err(e) = std::fs::create_dir_all(&persist_root) {
            self.log_hub(&format!("could not create persist root: {e}"));
            return CommandOutcome::Ignored;
        }
        let argv = validation_argv(&spec, &persist_root);
        let id = self.alloc_job();
        self.set_running(id, JobOp::Validate);
        self.validation = Some(ValidationJob {
            job_id: id,
            spec,
            phase: ValidationState::Building,
            paths: ValidationPaths {
                stamp,
                persist_root,
            },
            argv,
            harness_pid: None,
            reason: None,
        });
        self.log_hub("Runtime Validation: rebuilding purgatory-load (runtime-val-prep)");
        if !self.start_build(cargo, &[LOAD_PACKAGE], BuildReason::ValidatePrep, id, now) {
            self.finish_validation(
                ValidationState::OrchestrationFailed,
                Some("could not start cargo for runtime-val-prep".to_string()),
            );
            CommandOutcome::Ignored
        } else {
            CommandOutcome::Accepted
        }
    }

    fn request_stop_validation(&mut self, now: Instant) -> CommandOutcome {
        let _ = now;
        if !self.validation_is_active() {
            self.log_hub("Runtime Validation is not running");
            return CommandOutcome::Ignored;
        }
        self.set_validation_phase(ValidationState::Cancelling);
        self.abort_validation(ValidationState::Cancelled, "Runtime Validation cancelled");
        CommandOutcome::Accepted
    }

    fn load_phase(&self) -> LoadState {
        self.load
            .as_ref()
            .map(|v| v.phase)
            .unwrap_or(LoadState::Idle)
    }

    fn load_is_active(&self) -> bool {
        self.load.as_ref().is_some_and(|v| v.phase.is_active())
    }

    fn can_start_load(&self) -> bool {
        self.cargo_path.is_some()
            && !self.load_is_active()
            && !self.validation_is_active()
            && !self.job.blocks_start()
            && (self.state == ServerState::Ready
                || self.state == ServerState::Stopped
                || self.state == ServerState::Failed)
    }

    fn observe_load_last(&self) -> LoadLastResult {
        let dir = resolve_last_finished_run(&self.paths.root, self.load_is_active());
        let outcome = self.load.as_ref().and_then(|v| {
            if v.phase.is_active() || v.phase == LoadState::Idle {
                None
            } else {
                Some(v.phase)
            }
        });
        let summary = dir
            .as_ref()
            .map(|d| read_run_summary(d))
            .unwrap_or_default();
        LoadLastResult {
            outcome,
            dir,
            summary,
        }
    }

    fn set_load_phase(&mut self, phase: LoadState) {
        if let Some(job) = &mut self.load {
            job.phase = phase;
        }
    }

    fn finish_load(&mut self, phase: LoadState, reason: Option<String>) {
        if let Some(job) = &mut self.load {
            job.phase = phase;
            job.reason = reason;
            job.harness_pid = None;
        }
        if matches!(
            self.job,
            JobPhase::Running {
                op: JobOp::Load,
                ..
            } | JobPhase::Cancelling {
                op: JobOp::Load,
                ..
            }
        ) {
            self.clear_job();
        }
    }

    fn abort_load(&mut self, phase: LoadState, reason: &str) {
        if !self.load_is_active() {
            return;
        }
        if let Some(pid) = self.load.as_ref().and_then(|v| v.harness_pid) {
            self.backend.kill_tree(pid);
        }
        for d in self
            .backend
            .discover_workspace(LOAD_STEM, &self.paths.target_prefix())
        {
            self.backend.kill_tree(d.pid);
        }
        self.load_restart_after_stop = false;
        self.log_hub(reason);
        self.finish_load(phase, Some(reason.to_string()));
    }

    fn request_start_load(&mut self, spec: LoadSpec, now: Instant) -> CommandOutcome {
        if self.world.prefers_multi() {
            self.log_hub("Load Test uses the single-server launch");
            return CommandOutcome::Ignored;
        }
        if self.load_is_active() {
            self.log_hub("Load Test already running");
            return CommandOutcome::Ignored;
        }
        if self.validation_is_active() {
            self.log_hub("Refuse: Runtime Validation already running");
            return CommandOutcome::Ignored;
        }
        if !self
            .backend
            .discover_workspace(LOAD_STEM, &self.paths.target_prefix())
            .is_empty()
        {
            self.log_hub("Refuse: purgatory-load already running in this workspace");
            return CommandOutcome::Ignored;
        }
        if self.cargo_path.is_none() {
            self.log_hub("cargo is not on PATH");
            return CommandOutcome::Ignored;
        }
        let spec = spec.normalized();
        let metrics = self.health.poll_metrics(now);
        let compatible =
            load_probe_compatible(metrics.as_ref(), spec.count) && self.state == ServerState::Ready;
        let max_bots = metrics
            .as_ref()
            .map(|m| m.admission_cap as u32)
            .unwrap_or(u32::from(crate::config::LOAD_ADMISSION_CAP))
            .max(spec.count);
        let argv = load_argv(
            &spec,
            max_bots.max(u32::from(crate::config::LOAD_ADMISSION_CAP)),
        );
        let id = self.alloc_job();
        self.set_running(id, JobOp::Load);
        self.load = Some(LoadJob {
            job_id: id,
            spec: spec.clone(),
            phase: if compatible {
                LoadState::Running
            } else {
                LoadState::PreparingServer
            },
            argv: argv.clone(),
            harness_pid: None,
            reason: None,
            needs_restart: !compatible,
        });
        if compatible {
            self.log_hub(&format!(
                "Starting load test: {} bots / {} / {} / seed {}",
                spec.count,
                spec.profile.as_str(),
                spec.duration.as_cli(),
                spec.seed
            ));
            if !self.spawn_load_harness() {
                return CommandOutcome::Ignored;
            }
            return CommandOutcome::Accepted;
        }
        self.log_hub("Load Test: restarting server in load-mode (START LOAD is restart consent)");
        self.server_launch.extra_env = load_mode_extra_env();
        self.stop_server_for_load_restart(now);
        CommandOutcome::Accepted
    }

    fn request_stop_load(&mut self, now: Instant) -> CommandOutcome {
        let _ = now;
        if !self.load_is_active() {
            self.log_hub("Load Test is not running");
            return CommandOutcome::Ignored;
        }
        self.set_load_phase(LoadState::Cancelling);
        self.abort_load(LoadState::Cancelled, "Load Test stopped");
        CommandOutcome::Accepted
    }

    fn stop_server_for_load_restart(&mut self, now: Instant) {
        self.load_restart_after_stop = true;
        self.stop_probe();
        if self.server_alive() {
            self.set_state(ServerState::Stopping, None);
            if let Some(t) = &self.tracked {
                self.backend.kill_tree(t.pid);
            }
            self.set_load_phase(LoadState::PreparingServer);
            return;
        }
        self.set_load_phase(LoadState::WaitingForReady);
        self.start_server_process(now);
    }

    fn spawn_load_harness(&mut self) -> bool {
        let Some(job) = &self.load else {
            return false;
        };
        if job.harness_pid.is_some() {
            return true;
        }
        if !self.paths.load_exe().is_file() {
            self.finish_load(
                LoadState::OrchestrationFailed,
                Some("purgatory-load executable missing".to_string()),
            );
            return false;
        }
        let argv = job.argv.clone();
        let spec = SpawnSpec {
            program: self.paths.load_exe(),
            args: argv,
            cwd: self.paths.root.clone(),
            env: self.child_env(),
            env_remove: inherited_database_keys(),
            log_name: "load",
            ui_pump: false,
            lifetime: ProcessLifetime::Session,
        };
        match self
            .backend
            .spawn(spec, &self.incoming, &self.paths.dev_log_dir())
        {
            Ok(pid) => {
                if let Some(job) = &mut self.load {
                    job.harness_pid = Some(pid);
                    job.phase = LoadState::Running;
                    job.needs_restart = false;
                }
                self.log_hub("Load harness started");
                true
            }
            Err(e) => {
                self.finish_load(
                    LoadState::OrchestrationFailed,
                    Some(format!("failed to start purgatory-load: {e}")),
                );
                false
            }
        }
    }

    fn maybe_spawn_load_harness(&mut self) -> bool {
        let Some(job) = &self.load else {
            return false;
        };
        if !job.phase.is_active() {
            return false;
        }
        if job.phase == LoadState::WaitingForReady || job.needs_restart {
            if job.harness_pid.is_some() {
                return true;
            }
            return self.spawn_load_harness();
        }
        job.phase.is_active()
    }

    fn complete_load_harness_if_exited(&mut self) {
        let Some(pid) = self.load.as_ref().and_then(|v| v.harness_pid) else {
            return;
        };
        let Some(code) = self.backend.try_wait(pid) else {
            return;
        };
        let outcome = classify_load_exit(code);
        self.log_hub(&format!(
            "Load Test {} (harness exit {code})",
            outcome.as_str()
        ));
        self.finish_load(outcome, None);
    }

    fn request_analyze_last_run(&mut self) -> CommandOutcome {
        let Some(dir) = resolve_last_finished_run(&self.paths.root, self.load_is_active()) else {
            self.log_hub("No finished run found under logs/load");
            return CommandOutcome::Ignored;
        };
        let analyzer = self.paths.root.join("tools").join("analyze_load_run.py");
        if !analyzer.is_file() {
            self.log_hub("tools/analyze_load_run.py missing");
            return CommandOutcome::Ignored;
        }
        let py = find_in_path("python").or_else(|| find_in_path("py"));
        // macOS/Linux ship `python3`; on Windows `python3` is often a Store stub.
        #[cfg(not(windows))]
        let py = py.or_else(|| find_in_path("python3"));
        let Some(py) = py else {
            self.log_hub("Python not found on PATH for analyzer");
            return CommandOutcome::Ignored;
        };
        #[cfg(windows)]
        let (program, args) = {
            let cmd = format!(
                "\"{}\" \"{}\" \"{}\" & echo. & echo Analyzer finished. & pause",
                py.display(),
                analyzer.display(),
                dir.display()
            );
            (PathBuf::from("cmd.exe"), vec!["/k".to_string(), cmd])
        };
        #[cfg(not(windows))]
        let (program, args) = logged_unix_command(
            &self.paths.dev_log_dir().join("analyze.log"),
            &py,
            &[analyzer.as_path(), dir.as_path()],
        );
        let spec = SpawnSpec {
            program,
            args,
            cwd: self.paths.root.clone(),
            env: self.child_env(),
            env_remove: inherited_database_keys(),
            log_name: "analyze",
            ui_pump: false,
            lifetime: ProcessLifetime::Detached,
        };
        match self.backend.spawn_visible(spec) {
            Ok(_) => {
                self.log_hub(&format!("Analyze last finished: {}", dir.display()));
                CommandOutcome::Accepted
            }
            Err(e) => {
                self.log_hub(&format!("Analyze failed to start: {e}"));
                CommandOutcome::Ignored
            }
        }
    }

    fn request_open_load_logs(&mut self) -> CommandOutcome {
        let root = crate::validation::load_logs_root(&self.paths.root);
        let _ = std::fs::create_dir_all(&root);
        open_explorer(&root);
        self.log_hub(&format!("Opened load logs: {}", root.display()));
        CommandOutcome::Accepted
    }

    fn request_open_last_report(&mut self) -> CommandOutcome {
        let Some(dir) = resolve_last_finished_run(&self.paths.root, self.load_is_active()) else {
            self.log_hub("No finished run.");
            return CommandOutcome::Ignored;
        };
        let report = dir.join("report");
        if report.is_dir() {
            open_explorer(&report);
            self.log_hub(&format!("Opened last report: {}", report.display()));
        } else {
            open_explorer(&dir);
            self.log_hub(&format!(
                "No report/ yet; opened run folder: {}",
                dir.display()
            ));
        }
        CommandOutcome::Accepted
    }

    fn client_still_alive(&mut self, client: &TrackedProcess) -> bool {
        if client.stopped {
            return false;
        }
        match client.origin {
            ProcessOrigin::Spawned => self.backend.is_alive(client.pid),
            ProcessOrigin::Adopted => {
                let prefix = self.paths.target_prefix();
                self.backend
                    .discover_workspace(CLIENT_STEM, &prefix)
                    .iter()
                    .any(|found| {
                        found.pid == client.pid
                            && exe_paths_match(&found.exe_path, &client.exe_path)
                    })
            }
        }
    }

    fn prune_clients(&mut self) {
        let mut closed = 0usize;
        let existing = std::mem::take(&mut self.clients);
        let mut next = Vec::with_capacity(existing.len());
        for mut client in existing {
            if self.client_still_alive(&client) {
                next.push(client);
            } else if self.multiplayer_test {
                client.stopped = true;
                closed += 1;
                next.push(client);
            } else {
                closed += 1;
            }
        }
        self.clients = next;
        let live = self.clients.iter().filter(|client| !client.stopped).count();
        let _ = closed;
        if live < self.last_client_live {
            let dropped = self.last_client_live - live;
            if dropped == 1 {
                self.log_hub("Client closed");
            } else {
                self.log_hub(&format!("{dropped} clients closed"));
            }
        }
        self.last_client_live = live;
    }

    fn take_test_slot(&mut self) -> Option<u32> {
        for slot in 1..=4 {
            let candidates: Vec<(u32, bool)> = self
                .clients
                .iter()
                .filter(|client| client.slot == slot)
                .map(|client| (client.pid, client.stopped))
                .collect();
            let busy = candidates
                .iter()
                .any(|(pid, stopped)| !stopped && self.backend.is_alive(*pid));
            if !busy {
                self.clients
                    .retain(|client| !(client.slot == slot && client.stopped));
                return Some(slot);
            }
        }
        None
    }

    fn client_exe_locked_or_running(&mut self) -> bool {
        if self.clients.iter().any(|client| !client.stopped) {
            return true;
        }
        if !self
            .backend
            .discover_workspace(CLIENT_STEM, &self.paths.target_prefix())
            .is_empty()
        {
            return true;
        }
        exe_appears_locked(&self.paths.client_exe())
    }

    fn animation_lab_exe_locked_or_running(&mut self) -> bool {
        if !self
            .backend
            .discover_workspace(ANIMATION_LAB_STEM, &self.paths.target_prefix())
            .is_empty()
        {
            return true;
        }
        exe_appears_locked(&self.paths.animation_lab_exe())
    }

    fn set_multiplayer_test(&mut self, enabled: bool) -> CommandOutcome {
        self.multiplayer_test = enabled;
        if enabled {
            if self.multiplayer_grant.is_none() {
                self.multiplayer_grant = Some(new_multiplayer_grant());
            }
            self.log_hub(
                "Multiplayer Test Mode ON. Four local client slots. Each client still needs its own account. This is not a server-side bypass.",
            );
        } else {
            self.multiplayer_grant = None;
            self.log_hub(
                "Multiplayer Test Mode OFF. The next launch uses the ordinary one-client machine lock.",
            );
        }
        CommandOutcome::Accepted
    }

    fn occupied_client_slots(&mut self) -> u32 {
        let rows: Vec<(u32, bool)> = self
            .clients
            .iter()
            .map(|client| (client.pid, client.stopped))
            .collect();
        let live = rows
            .iter()
            .filter(|(pid, stopped)| !stopped && self.backend.is_alive(*pid))
            .count() as u32;
        live.saturating_add(self.pending_clients)
    }

    fn request_clients(&mut self, count: u32, now: Instant) -> CommandOutcome {
        if self.cargo_path.is_none() {
            self.log_hub("cargo is not on PATH");
            return CommandOutcome::Ignored;
        }
        let accepted =
            accepted_client_launches(self.multiplayer_test, self.occupied_client_slots(), count);
        if accepted == 0 {
            if self.multiplayer_test {
                self.log_hub(
                    "Multiplayer Test Mode refused the launch. Four client slots are already in use.",
                );
            } else {
                self.log_hub(
                    "Ordinary launch keeps one client on this machine. Turn on Multiplayer Test Mode for more.",
                );
            }
            return CommandOutcome::Ignored;
        }
        if accepted < count {
            self.log_hub(&format!(
                "Multiplayer Test Mode queued {accepted} of {count}. The maximum is four slots."
            ));
        }
        let count = accepted;
        self.pending_clients = self.pending_clients.saturating_add(count);
        self.log_hub(&format!(
            "Client request +{count} (queued={})",
            self.pending_clients
        ));
        if self.state != ServerState::Ready {
            self.log_hub(&format!(
                "Clients queued until server is Ready (state={})",
                self.state.as_str()
            ));
            return CommandOutcome::Accepted;
        }
        if self.client_exe_locked_or_running() {
            let exe = self.paths.client_exe();
            self.log_hub(&format!(
                "WARNING: client already running; cannot rebuild (exe locked at {}). Stop clients first to pick up a new build. Launching existing exe — not verified as the current workspace commit.",
                exe.display()
            ));
            self.drain_client_queue_inner(now, true);
            return CommandOutcome::Accepted;
        }
        if let Some(cargo) = self.cargo_path.clone() {
            let id = self.alloc_job();
            self.set_running(id, JobOp::Build);
            if !self.start_build(cargo, &[CLIENT_PACKAGE], BuildReason::OpenClient, id, now) {
                self.clear_job();
                self.drain_client_queue_inner(now, true);
            }
        }
        CommandOutcome::Accepted
    }

    fn request_lobby_frontend(&mut self, now: Instant) -> CommandOutcome {
        if self.cargo_path.is_none() {
            self.log_hub("cargo is not on PATH");
            return CommandOutcome::Ignored;
        }
        self.pending_lobby_client = true;
        self.log_hub(
            "Lobby character select queued. This client talks to the Lobby and does not join a gameplay channel. Ordinary +1 remains the playable login.",
        );
        self.drain_lobby_client(now, false);
        CommandOutcome::Accepted
    }

    /// Launch the Lobby inspection client without waiting for a gameplay server.
    fn drain_lobby_client(&mut self, now: Instant, skip_rebuild: bool) {
        if !self.pending_lobby_client {
            return;
        }
        if self
            .build
            .as_ref()
            .is_some_and(|build| build.reason == BuildReason::OpenClient)
        {
            return;
        }
        let locked = self.client_exe_locked_or_running();
        if !skip_rebuild && !locked {
            if self.build.is_some() {
                return;
            }
            if let Some(cargo) = self.cargo_path.clone() {
                let id = self.alloc_job();
                self.set_running(id, JobOp::Build);
                if self.start_build(cargo, &[CLIENT_PACKAGE], BuildReason::OpenClient, id, now) {
                    self.log_hub("Lobby character select waits for a fresh client build");
                    return;
                }
                self.clear_job();
            }
        }
        if !self.paths.client_exe().is_file() {
            self.pending_lobby_client = false;
            self.log_hub("Lobby character select FAILED: client executable missing");
            return;
        }
        if locked {
            self.log_hub(
                "WARNING: client already running; launching the existing exe for Lobby select. Stop clients first to pick up a new build.",
            );
        }
        self.lobby_client_launch = true;
        if self.start_one_client() {
            self.pending_lobby_client = false;
        } else {
            self.lobby_client_launch = false;
            self.pending_lobby_client = false;
            self.log_hub("Lobby character select FAILED");
        }
    }

    fn drain_client_queue(&mut self, now: Instant) {
        self.drain_client_queue_inner(now, false);
    }

    /// Launch queued clients.
    ///
    /// `skip_rebuild` is for a launch that already ran Open Client cargo, or
    /// for the locked-exe fallback. A client requested while the server is
    /// still building must not start whatever `purgatory-client.exe` is
    /// already on disk: that binary can predate the workspace the Hub just
    /// labeled (#145 channel picker and map fade).
    fn drain_client_queue_inner(&mut self, now: Instant, skip_rebuild: bool) {
        if self.state != ServerState::Ready {
            return;
        }
        if self.pending_clients == 0 {
            return;
        }
        if now < self.client_stagger_until {
            return;
        }
        // Never launch while open-client cargo is rewriting the exe (Access Denied).
        if self
            .build
            .as_ref()
            .is_some_and(|b| b.reason == BuildReason::OpenClient)
        {
            return;
        }
        let locked = self.client_exe_locked_or_running();
        if !skip_rebuild && !locked {
            if self.build.is_some() {
                return;
            }
            if let Some(cargo) = self.cargo_path.clone() {
                let id = self.alloc_job();
                self.set_running(id, JobOp::Build);
                if self.start_build(cargo, &[CLIENT_PACKAGE], BuildReason::OpenClient, id, now) {
                    self.log_hub("Queued client waits for a fresh client build");
                    return;
                }
                self.clear_job();
            }
        }
        if !self.paths.client_exe().is_file() {
            return;
        }
        if self.start_one_client() {
            self.pending_clients = self.pending_clients.saturating_sub(1);
            if self.pending_clients > 0 {
                self.client_stagger_until = now + CLIENT_STAGGER;
            }
        } else {
            let left = self.pending_clients;
            self.pending_clients = 0;
            self.log_hub(&format!(
                "Client launch FAILED; cleared queue (was {left}). See activity log for spawn error."
            ));
        }
    }

    fn clear_pending_clients_for_server_failure(&mut self, reason: &str) {
        if self.pending_clients == 0 {
            return;
        }
        let n = self.pending_clients;
        self.pending_clients = 0;
        self.log_hub(&format!(
            "Cleared {n} queued client(s): {reason} (server must be Ready to launch)"
        ));
    }

    fn last_probe_log_line(&self) -> Option<String> {
        let path = self.paths.dev_log_dir().join("probe.log");
        let text = std::fs::read_to_string(path).ok()?;
        text.lines()
            .rev()
            .find(|l| !l.trim().is_empty())
            .map(|l| l.trim().to_string())
    }

    fn probe_detail_indicates_protocol_skew(detail: &str) -> bool {
        let detail = detail.to_ascii_lowercase();
        detail.contains("version_mismatch")
            || detail.contains("version mismatch")
            || detail.contains("protocol mismatch")
    }

    fn client_log_name(slot: u32) -> &'static str {
        match slot {
            1 => "client-1",
            2 => "client-2",
            3 => "client-3",
            4 => "client-4",
            _ => "client",
        }
    }

    fn client_launch_env(&self) -> Vec<(String, String)> {
        let mut env = self.child_env();
        // Public Director list only. The service token stays on channel processes.
        env.push((
            "PURGATORY_DIRECTOR_URL".to_string(),
            format!("http://{LISTEN_HOST}:{DIRECTOR_PORT}"),
        ));
        env
    }

    fn start_one_client(&mut self) -> bool {
        let exe = self.paths.client_exe();
        if !exe.is_file() {
            self.log_hub("Client executable missing");
            return false;
        }
        let n = if self.multiplayer_test {
            let Some(slot) = self.take_test_slot() else {
                self.log_hub(
                    "Multiplayer Test Mode refused the launch. Four client slots are already in use.",
                );
                return false;
            };
            slot
        } else {
            self.client_serial = self.client_serial.saturating_add(1);
            self.client_serial
        };
        let log_name = Self::client_log_name(n);
        let mut env = self.client_launch_env();
        env.push(("PURGATORY_CLIENT_SLOT".to_string(), n.to_string()));
        if self.multiplayer_test {
            let grant = self
                .multiplayer_grant
                .get_or_insert_with(new_multiplayer_grant);
            env.push((
                "PURGATORY_MULTIPLAYER_TEST_GRANT".to_string(),
                grant.clone(),
            ));
            self.log_hub(&format!(
                "Multiplayer Test Mode launching slot {n}. The grant is not written to the log."
            ));
        }
        if self.lobby_client_launch {
            self.lobby_client_launch = false;
            env.push((
                "PURGATORY_LOBBY_URL".to_string(),
                format!("http://{LISTEN_HOST}:{LOBBY_PORT}"),
            ));
            env.push((
                "PURGATORY_AUTH_URL".into(),
                format!("http://{LISTEN_HOST}:{}", crate::world::AUTH_PORT),
            ));
            self.log_hub(
                "Launched Lobby character select. Equipped appearance comes from the Lobby roster. The ordinary +1 client remains the playable channel login and does not show that equipment.",
            );
        }
        let spec = SpawnSpec {
            program: exe.clone(),
            args: Vec::new(),
            cwd: self.paths.root.clone(),
            env,
            env_remove: inherited_database_keys(),
            log_name,
            ui_pump: false,
            lifetime: ProcessLifetime::Detached,
        };
        match self
            .backend
            .spawn(spec, &self.incoming, &self.paths.dev_log_dir())
        {
            Ok(pid) => {
                self.clients.push(TrackedProcess {
                    pid,
                    origin: ProcessOrigin::Spawned,
                    exe_path: exe.clone(),
                    slot: n,
                    stopped: false,
                });
                self.last_client_live = self.clients.len();
                self.log_hub(&format!(
                    "Opening client {n} pid={pid} log={log_name}.log EXE={}",
                    exe.display()
                ));
                true
            }
            Err(e) => {
                self.log_hub(&format!("Client {n} failed to start: {e}"));
                false
            }
        }
    }

    fn request_stop_client(&mut self, pid: u32) -> CommandOutcome {
        let Some(index) = self.clients.iter().position(|c| c.pid == pid) else {
            self.log_hub(&format!("Client pid {pid} is not tracked by this Hub"));
            return CommandOutcome::Ignored;
        };
        let tracked = self.clients.remove(index);
        if !self.backend.is_alive(tracked.pid) {
            self.log_hub(&format!("Client {pid} was already gone"));
            self.last_client_live = self.clients.len();
            return CommandOutcome::Accepted;
        }
        let Some(live) = self.backend.process_identity(tracked.pid) else {
            self.log_hub(&format!(
                "Refusing to stop client pid {pid}: process identity could not be verified"
            ));
            self.clients.insert(index, tracked);
            return CommandOutcome::Ignored;
        };
        if !exe_paths_match(&live.exe_path, &tracked.exe_path) {
            self.log_hub(&format!(
                "Refusing to stop client pid {pid}: live executable does not match the tracked client"
            ));
            self.clients.insert(index, tracked);
            return CommandOutcome::Ignored;
        }
        self.backend.kill_tree(tracked.pid);
        self.last_client_live = self.clients.len();
        self.log_hub(&format!("Stopped client pid {pid}"));
        CommandOutcome::Accepted
    }

    fn request_stop_clients(&mut self) -> CommandOutcome {
        self.pending_clients = 0;
        let mut n = 0;
        for c in std::mem::take(&mut self.clients) {
            self.backend.kill_tree(c.pid);
            n += 1;
        }
        let extra = self
            .backend
            .discover_workspace(CLIENT_STEM, &self.paths.target_prefix());
        let extra_n = extra.len();
        for d in extra {
            self.backend.kill_tree(d.pid);
        }
        self.last_client_live = 0;
        if n == 0 && extra_n == 0 {
            self.log_hub("No client processes");
        } else {
            self.log_hub("Stopped client(s)");
        }
        CommandOutcome::Accepted
    }

    fn adopt_clients_on_startup(&mut self) {
        let found = self
            .backend
            .discover_workspace(CLIENT_STEM, &self.paths.target_prefix());
        for d in found {
            if self.clients.iter().any(|c| c.pid == d.pid) {
                continue;
            }
            self.client_serial = self.client_serial.saturating_add(1);
            let slot = self.client_serial;
            self.clients.push(TrackedProcess {
                pid: d.pid,
                origin: ProcessOrigin::Adopted,
                exe_path: d.exe_path.clone(),
                slot,
                stopped: false,
            });
            self.log_hub(&format!("Adopted client {slot} pid {}", d.pid));
        }
        self.last_client_live = self.clients.len();
    }

    fn request_quality_gate(&mut self) -> CommandOutcome {
        if self.cargo_path.is_none() {
            self.log_hub("cargo is not on PATH");
            return CommandOutcome::Ignored;
        }
        let gate = self.paths.check_script();
        if !gate.is_file() {
            self.log_hub(&format!(
                "scripts/{} missing",
                gate.file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("check script")
            ));
            return CommandOutcome::Ignored;
        }
        #[cfg(windows)]
        let (program, args) = (
            PathBuf::from("powershell.exe"),
            vec![
                "-NoProfile".to_string(),
                "-ExecutionPolicy".to_string(),
                "Bypass".to_string(),
                "-NoExit".to_string(),
                "-File".to_string(),
                gate.display().to_string(),
            ],
        );
        // No console window to show on macOS/Linux: run check.sh with its
        // output captured in the same log the Logs tab and pipeline read.
        #[cfg(not(windows))]
        let (program, args) = logged_unix_command(
            &self.paths.dev_log_dir().join("quality-gate.log"),
            std::path::Path::new("bash"),
            &[gate.as_path()],
        );
        let spec = SpawnSpec {
            program,
            args,
            cwd: self.paths.root.clone(),
            env: self.child_env(),
            env_remove: inherited_database_keys(),
            log_name: "quality-gate",
            ui_pump: false,
            lifetime: ProcessLifetime::Detached,
        };
        match self.backend.spawn_visible(spec) {
            Ok(_) => {
                self.log_hub("Quality gate started");
                CommandOutcome::Accepted
            }
            Err(e) => {
                self.log_hub(&format!("Quality gate failed to start: {e}"));
                CommandOutcome::Ignored
            }
        }
    }

    fn request_launch_animation_lab(&mut self, now: Instant) -> CommandOutcome {
        if self
            .build
            .as_ref()
            .is_some_and(|b| b.reason == BuildReason::OpenAnimationLab)
        {
            self.log_hub("Animation Lab build already in progress");
            return CommandOutcome::Accepted;
        }
        let exe = self.paths.animation_lab_exe();
        if exe.is_file() {
            return self.spawn_animation_lab();
        }
        let Some(cargo) = self.cargo_path.clone() else {
            self.log_hub("cargo is not on PATH; cannot build Animation Lab");
            return CommandOutcome::Ignored;
        };
        if self.job.blocks_start() || self.build.is_some() {
            self.log_hub("Hub is busy; wait for the current job before launching Animation Lab");
            return CommandOutcome::Ignored;
        }
        let id = self.alloc_job();
        self.set_running(id, JobOp::Build);
        self.pending_animation_lab = true;
        if !self.start_build(
            cargo,
            &[ANIMATION_LAB_PACKAGE],
            BuildReason::OpenAnimationLab,
            id,
            now,
        ) {
            self.pending_animation_lab = false;
            self.clear_job();
            return CommandOutcome::Ignored;
        }
        CommandOutcome::Accepted
    }

    fn spawn_animation_lab(&mut self) -> CommandOutcome {
        let exe = self.paths.animation_lab_exe();
        if !exe.is_file() {
            self.log_hub("Animation Lab executable missing");
            return CommandOutcome::Ignored;
        }
        let spec = SpawnSpec {
            program: exe.clone(),
            args: Vec::new(),
            cwd: self.paths.root.clone(),
            env: self.child_env(),
            env_remove: inherited_database_keys(),
            log_name: "animation-lab",
            ui_pump: false,
            lifetime: ProcessLifetime::Detached,
        };
        match self.backend.spawn_visible(spec) {
            Ok(pid) => {
                self.log_hub(&format!(
                    "Animation Lab launched pid={pid} EXE={}",
                    exe.display()
                ));
                CommandOutcome::Accepted
            }
            Err(e) => {
                self.log_hub(&format!("Animation Lab failed to start: {e}"));
                CommandOutcome::Ignored
            }
        }
    }

    fn request_phase78_gate(&mut self) -> CommandOutcome {
        if self.cargo_path.is_none() {
            self.log_hub("cargo is not on PATH");
            return CommandOutcome::Ignored;
        }
        if self.phase78_gate_owns_ladder() {
            self.log_hub("Phase 7.8 gate already running");
            return CommandOutcome::Ignored;
        }
        let gate = self.paths.phase78_gate_script();
        if !gate.is_file() {
            self.log_hub("scripts/phase_78_gate.ps1 missing");
            return CommandOutcome::Ignored;
        }
        // Exit with the script (no -NoExit) so Hub can clear ladder isolation when the gate ends.
        // The gate is a PowerShell script: Windows PowerShell on Windows,
        // PowerShell 7 (`pwsh`) elsewhere. A missing `pwsh` surfaces as the
        // "failed to start" log line below.
        let powershell = if cfg!(windows) {
            "powershell.exe"
        } else {
            "pwsh"
        };
        let spec = SpawnSpec {
            program: PathBuf::from(powershell),
            args: vec![
                "-NoProfile".to_string(),
                "-ExecutionPolicy".to_string(),
                "Bypass".to_string(),
                "-File".to_string(),
                gate.display().to_string(),
            ],
            cwd: self.paths.root.clone(),
            env: self.child_env(),
            env_remove: inherited_database_keys(),
            log_name: "phase78-gate",
            ui_pump: false,
            lifetime: ProcessLifetime::Detached,
        };
        match self.backend.spawn_visible(spec) {
            Ok(pid) => {
                self.begin_phase78_gate_isolation(pid);
                self.log_hub(&format!(
                    "Phase 7.8 performance gate started (pid {pid}); Hub will not adopt/probe ladder servers until it exits"
                ));
                CommandOutcome::Accepted
            }
            Err(e) => {
                self.log_hub(&format!("Phase 7.8 gate failed to start: {e}"));
                CommandOutcome::Ignored
            }
        }
    }

    /// True while Hub-launched Phase 7.8 gate process is alive.
    pub(crate) fn phase78_gate_owns_ladder(&mut self) -> bool {
        self.refresh_phase78_gate_isolation();
        self.phase78_gate_pid.is_some()
    }

    fn refresh_phase78_gate_isolation(&mut self) {
        let Some(pid) = self.phase78_gate_pid else {
            return;
        };
        if self.backend.is_alive(pid) {
            return;
        }
        self.phase78_gate_pid = None;
        self.log_hub("Phase 7.8 gate process exited; Hub server discovery/adoption restored");
    }

    fn begin_phase78_gate_isolation(&mut self, pid: u32) {
        self.phase78_gate_pid = Some(pid);
        self.stop_probe();
        // If Hub already adopted a foreign workspace server (typical ladder PID), release it
        // without killing — the gate owns that process.
        if self
            .tracked
            .as_ref()
            .is_some_and(|t| t.origin == ProcessOrigin::Adopted)
        {
            self.release_adopted_server_for_phase78_gate();
        }
    }

    /// Forgets the tracked server and the DEV_ADMIN token that belonged to it.
    fn clear_tracked_server(&mut self) {
        self.tracked = None;
        self.dev_admin_token = None;
    }

    fn release_adopted_server_for_phase78_gate(&mut self) {
        self.stop_probe();
        self.dev_admin_token = None;
        if let Some(t) = self.tracked.take() {
            self.backend.detach(t.pid);
            self.log_hub(&format!(
                "Released adopted server pid {} during Phase 7.8 gate (not killing; ladder-owned)",
                t.pid
            ));
        }
        self.seen_alive = false;
        self.verify_started_at = None;
        self.reset_health();
        if matches!(
            self.state,
            ServerState::Starting
                | ServerState::Verifying
                | ServerState::Ready
                | ServerState::Degraded
                | ServerState::Failed
        ) {
            self.set_state(ServerState::Stopped, None);
        }
        self.clear_job();
    }

    fn request_rebuild(&mut self, now: Instant) -> CommandOutcome {
        let Some(cargo) = self.cargo_path.clone() else {
            self.log_hub("cargo is not on PATH");
            return CommandOutcome::Ignored;
        };
        let mut packages: Vec<&str> = Vec::new();
        let server_running = !self.workspace_game_servers().is_empty() || self.server_alive();
        if server_running {
            self.log_hub("Rebuild skips server (purgatory-server.exe is running; Stop first)");
        } else {
            packages.push(SERVER_PACKAGE);
        }
        let clients_running = self.client_exe_locked_or_running();
        if clients_running {
            self.log_hub(&format!(
                "Rebuild {}: skips client (clients are running)",
                self.paths.profile.as_str()
            ));
        } else {
            packages.push(CLIENT_PACKAGE);
        }
        let lab_running = self.animation_lab_exe_locked_or_running();
        if lab_running {
            self.log_hub(
                "Rebuild skips Animation Lab (purgatory-animation-lab.exe is running; close it first)",
            );
        } else {
            packages.push(ANIMATION_LAB_PACKAGE);
        }
        if packages.is_empty() {
            self.log_hub(
                "Rebuild skipped: server, client, and Animation Lab are running (Stop / close first)",
            );
            return CommandOutcome::Ignored;
        }
        let id = self.alloc_job();
        self.set_running(id, JobOp::Build);
        if !self.start_build(cargo, &packages, BuildReason::Rebuild, id, now) {
            self.clear_job();
            return CommandOutcome::Ignored;
        }
        CommandOutcome::Accepted
    }

    fn request_kill_all(&mut self, now: Instant) -> CommandOutcome {
        let _ = now;
        self.pending_clients = 0;
        self.load_restart_after_stop = false;
        self.validation_restart_after_stop = false;
        self.restart_after_stop = false;
        self.abort_validation(
            ValidationState::Cancelled,
            "Kill All cleared Runtime Validation",
        );
        self.abort_load(LoadState::Cancelled, "Kill All cleared Load Test");
        self.stop_probe();
        if let Some(gate_pid) = self.phase78_gate_pid.take() {
            self.backend.kill_tree(gate_pid);
            self.log_hub("Kill All stopped Phase 7.8 gate process");
        }
        if let Some(build) = self.build.take() {
            self.backend.kill_tree(build.pid);
        }
        let _cargo_n = self.backend.kill_workspace_cargo(&self.paths.root);
        let servers = self.workspace_game_servers();
        let server_n = servers.len();
        for d in servers {
            self.remember_intentional_stop(d.pid);
            self.backend.kill_tree(d.pid);
        }
        self.dev_admin_token = None;
        if let Some(t) = self.tracked.take() {
            self.remember_intentional_stop(t.pid);
            self.backend.kill_tree(t.pid);
        }
        let mut client_n = 0usize;
        for c in std::mem::take(&mut self.clients) {
            self.backend.kill_tree(c.pid);
            client_n += 1;
        }
        let clients = self
            .backend
            .discover_workspace(CLIENT_STEM, &self.paths.target_prefix());
        client_n += clients.len();
        for d in clients {
            self.backend.kill_tree(d.pid);
        }
        self.last_client_live = 0;
        let loads = self
            .backend
            .discover_workspace(LOAD_STEM, &self.paths.target_prefix());
        let load_n = loads.len();
        for d in loads {
            self.backend.kill_tree(d.pid);
        }
        for stem in [DIRECTOR_STEM, AUTH_STEM, LOBBY_STEM] {
            for found in self
                .backend
                .discover_workspace(stem, &self.paths.target_prefix())
            {
                self.backend.kill_tree(found.pid);
            }
        }
        let ctx = self.world_context();
        self.world.kill_tracked(&mut self.backend, &ctx);
        for line in self.world.take_logs() {
            self.log_hub(&line);
        }
        self.world.abandon();
        self.seen_alive = false;
        self.set_state(ServerState::Stopped, None);
        self.reset_health();
        self.clear_job();
        self.log_hub(&format!(
            "Kill all  (server={server_n}  clients={client_n}  load={load_n})"
        ));
        CommandOutcome::Accepted
    }

    fn set_build_profile(&mut self, profile: BuildProfile) -> CommandOutcome {
        self.paths.set_profile(profile);
        self.log_hub(&format!("Profile: {}", profile.as_str()));
        CommandOutcome::Accepted
    }

    fn set_log_level(&mut self, level: LogLevel) -> CommandOutcome {
        self.log_level = level;
        self.log_hub(&format!("Log level: {}", level.as_str()));
        CommandOutcome::Accepted
    }

    fn stop_server_for_validation_restart(&mut self, now: Instant) {
        self.validation_restart_after_stop = true;
        self.stop_probe();
        if self.server_alive() {
            self.set_state(ServerState::Stopping, None);
            if let Some(t) = &self.tracked {
                self.backend.kill_tree(t.pid);
            }
            self.set_validation_phase(ValidationState::PreparingServer);
            return;
        }
        self.set_validation_phase(ValidationState::WaitingForReady);
        self.start_server_process(now);
    }

    fn begin_print_server_env(&mut self, now: Instant) {
        let persist = self
            .validation
            .as_ref()
            .map(|v| v.paths.persist_root.clone());
        let Some(persist) = persist else {
            return;
        };
        let spec = SpawnSpec {
            program: self.paths.load_exe(),
            args: vec!["--print-server-env".to_string()],
            cwd: self.paths.root.clone(),
            env: self.child_env(),
            env_remove: inherited_database_keys(),
            log_name: "load",
            ui_pump: false,
            lifetime: ProcessLifetime::Session,
        };
        match self.backend.run_capture(spec) {
            Ok(out) => {
                if out.exit != 0 || is_stale_binary_stderr(&out.stderr) {
                    self.log_hub(&format!(
                        "Runtime Validation: --print-server-env failed exit={} (stale binary is hard-fail)",
                        out.exit
                    ));
                    self.finish_validation(
                        ValidationState::OrchestrationFailed,
                        Some(format!(
                            "--print-server-env failed exit {}{}",
                            out.exit,
                            if is_stale_binary_stderr(&out.stderr) {
                                "; unexpected argument (stale binary)"
                            } else {
                                ""
                            }
                        )),
                    );
                    return;
                }
                match parse_print_server_env(&out.stdout) {
                    Ok(printed) => {
                        self.server_launch.extra_env = merge_server_env(&persist, printed);
                        self.log_hub(
                            "Runtime Validation: restarting server with load-mode ExtraEnv",
                        );
                        self.stop_server_for_validation_restart(now);
                    }
                    Err(e) => {
                        self.finish_validation(ValidationState::OrchestrationFailed, Some(e));
                    }
                }
            }
            Err(e) => {
                self.finish_validation(
                    ValidationState::OrchestrationFailed,
                    Some(format!("--print-server-env: {e}")),
                );
            }
        }
    }

    fn maybe_spawn_validation_harness(&mut self) -> bool {
        let Some(job) = &self.validation else {
            return false;
        };
        if job.phase != ValidationState::WaitingForReady {
            return job.phase.is_active();
        }
        if job.harness_pid.is_some() {
            return true;
        }
        let argv = job.argv.clone();
        let spec = SpawnSpec {
            program: self.paths.load_exe(),
            args: argv,
            cwd: self.paths.root.clone(),
            env: self.child_env(),
            env_remove: inherited_database_keys(),
            log_name: "load",
            ui_pump: false,
            lifetime: ProcessLifetime::Session,
        };
        match self
            .backend
            .spawn(spec, &self.incoming, &self.paths.dev_log_dir())
        {
            Ok(pid) => {
                if let Some(job) = &mut self.validation {
                    job.harness_pid = Some(pid);
                    job.phase = ValidationState::Running;
                }
                self.log_hub("Runtime Validation harness started");
                true
            }
            Err(e) => {
                self.finish_validation(
                    ValidationState::OrchestrationFailed,
                    Some(format!("failed to start purgatory-load: {e}")),
                );
                false
            }
        }
    }

    fn complete_validation_harness_if_exited(&mut self) {
        let Some(pid) = self.validation.as_ref().and_then(|v| v.harness_pid) else {
            return;
        };
        let Some(code) = self.backend.try_wait(pid) else {
            return;
        };
        let outcome = classify_harness_exit(code);
        self.log_hub(&format!(
            "Runtime Validation {} (harness exit {code})",
            outcome.as_str()
        ));
        self.finish_validation(outcome, None);
    }

    fn server_launch_env(&self) -> Vec<(String, String)> {
        let mut env = self.child_env();
        if let Some(config) = &self.local_database {
            env.extend(config.runtime_env());
        }
        env.extend(
            self.server_launch
                .extra_env
                .iter()
                .map(|(k, v)| (k.clone(), v.clone())),
        );
        let shutdown = self.paths.dev_log_dir().join("server.shutdown");
        env.push((
            "PURGATORY_SHUTDOWN_FILE".to_string(),
            shutdown.to_string_lossy().replace('\\', "/"),
        ));
        if let Some(token) = &self.dev_admin_token {
            env.push((
                purgatory_common::DEV_ADMIN_TOKEN_ENV.to_string(),
                token.as_str().to_string(),
            ));
        }
        env
    }

    fn log_database_detail(&mut self) {
        let detail = self.database_detail.clone();
        self.log_hub(&detail);
    }

    fn database_admits_gameplay(&self) -> bool {
        self.database_pid.is_none()
            && self.database_shutdown_deadline.is_none()
            && self.database_status != "missing"
            && self.database_status != "error"
    }

    fn database_log_path(&self) -> PathBuf {
        self.paths.dev_log_dir().join("database.log")
    }

    /// Game servers under `target\`. Database administration uses the same executable.
    fn workspace_game_servers(&mut self) -> Vec<crate::process::DiscoveredProcess> {
        let admin = self.database_pid;
        self.backend
            .discover_workspace(SERVER_STEM, &self.paths.target_prefix())
            .into_iter()
            .filter(|found| Some(found.pid) != admin)
            .filter(|found| !crate::process::is_database_admin_command(&found.args))
            .collect()
    }

    fn request_database_status(&mut self) -> CommandOutcome {
        self.spawn_database_admin(&["--database-status".to_string()], false, None)
    }

    fn request_database_create(&mut self, user: String, admin_password: String) -> CommandOutcome {
        let mut args = vec!["--database-create".to_string()];
        if !user.trim().is_empty() {
            args.push("--user".to_string());
            args.push(user.trim().to_string());
        }
        self.spawn_database_admin(&args, true, Some(admin_password))
    }

    fn request_database_add_user(&mut self, user: String) -> CommandOutcome {
        let user = user.trim().to_string();
        if user.is_empty() {
            self.database_detail = "Enter a development username".to_string();
            return CommandOutcome::Ignored;
        }
        self.spawn_database_admin(
            &[
                "--database-add-user".to_string(),
                "--user".to_string(),
                user,
            ],
            true,
            None,
        )
    }

    fn request_database_reset(
        &mut self,
        confirm: String,
        admin_password: String,
        now: Instant,
    ) -> CommandOutcome {
        if self.database_pid.is_some() || self.database_shutdown_deadline.is_some() {
            self.log_hub("Database operation already running");
            return CommandOutcome::Ignored;
        }
        if confirm != "Purgatory_dev" {
            self.database_status = "error".to_string();
            self.database_detail = "Reset confirmation must be exactly Purgatory_dev".to_string();
            let detail = self.database_detail.clone();
            self.log_hub(&detail);
            return CommandOutcome::Ignored;
        }
        if let Some(reason) = self.database_config_error.clone() {
            self.database_status = "error".to_string();
            self.database_detail = reason;
            self.log_database_detail();
            return CommandOutcome::Ignored;
        }
        if admin_password.is_empty() {
            self.database_status = "error".to_string();
            self.database_detail = "Enter the PostgreSQL administrator password. Create and Reset do not read it from config/local/database.env".into();
            self.log_database_detail();
            return CommandOutcome::Ignored;
        }
        let servers = self.workspace_game_servers();
        let tracked = self.tracked.as_ref().map(|process| process.pid);
        if servers.iter().any(|found| Some(found.pid) != tracked) {
            self.database_detail =
                "Reset refused: another server is using this workspace".to_string();
            self.log_database_detail();
            return CommandOutcome::Ignored;
        }
        if self.server_alive() {
            let path = self.paths.dev_log_dir().join("server.shutdown");
            if std::fs::write(&path, b"shutdown").is_err() {
                self.database_detail = "Reset refused: could not request server shutdown".into();
                self.log_database_detail();
                return CommandOutcome::Ignored;
            }
            let log_path = self.paths.dev_log_dir().join("server.log");
            self.database_shutdown_log_offset = std::fs::metadata(&log_path)
                .map(|meta| meta.len())
                .unwrap_or(0);
            self.database_shutdown_pid = self.tracked.as_ref().map(|process| process.pid);
            self.database_shutdown_deadline = Some(now + std::time::Duration::from_secs(8));
            self.database_reset_confirm = Some(confirm);
            self.database_admin_secret = Some(admin_password.clone());
            self.database_reset_admin_password = Some(admin_password);
            self.database_detail = "Waiting for the game server to shut down".to_string();
            self.log_database_detail();
            return CommandOutcome::Accepted;
        }
        self.spawn_database_admin(
            &[
                "--database-reset".to_string(),
                "--confirm".to_string(),
                confirm,
            ],
            true,
            Some(admin_password),
        )
    }

    fn spawn_database_admin(
        &mut self,
        args: &[String],
        follow_status: bool,
        admin_password: Option<String>,
    ) -> CommandOutcome {
        if self.database_pid.is_some() || self.database_shutdown_deadline.is_some() {
            self.log_hub("Database operation already running");
            return CommandOutcome::Ignored;
        }
        let exe = self.paths.server_exe();
        if !exe.is_file() {
            self.database_status = "error".to_string();
            self.database_detail = "Build the server before administering the database".to_string();
            self.log_database_detail();
            return CommandOutcome::Ignored;
        }
        let log_path = self.database_log_path();
        let _ = std::fs::remove_file(&log_path);
        if let Some(password) = admin_password
            .as_deref()
            .filter(|password| !password.is_empty())
        {
            self.database_admin_secret = Some(password.to_string());
        }
        let (env, env_remove) = match self.database_process_env(args, admin_password.as_deref()) {
            Ok(launch) => launch,
            Err(err) => {
                self.database_status = "error".to_string();
                self.database_detail = err;
                self.log_database_detail();
                self.database_admin_secret = None;
                return CommandOutcome::Ignored;
            }
        };
        let spec = SpawnSpec {
            program: exe,
            args: args.to_vec(),
            cwd: self.paths.root.clone(),
            env,
            env_remove,
            log_name: "database",
            ui_pump: false,
            lifetime: ProcessLifetime::Session,
        };
        match self
            .backend
            .spawn(spec, &self.incoming, &self.paths.dev_log_dir())
        {
            Ok(pid) => {
                self.database_pid = Some(pid);
                self.database_follow_status = follow_status;
                self.database_detail = "Database operation running".to_string();
                let kind = if follow_status {
                    "Database operation"
                } else {
                    "Database check"
                };
                self.log_hub(&format!("{kind} pid {pid} started"));
                CommandOutcome::Accepted
            }
            Err(err) => {
                self.database_status = "error".to_string();
                self.database_detail = "Database operation failed to start".to_string();
                self.log_hub(&format!("Database operation failed to start: {err}"));
                self.database_admin_secret = None;
                CommandOutcome::Ignored
            }
        }
    }

    fn poll_database(&mut self, now: Instant) {
        if self.database_shutdown_deadline.is_some() {
            let pid = self.database_shutdown_pid;
            let tail = read_log_tail(
                &self.paths.dev_log_dir().join("server.log"),
                self.database_shutdown_log_offset,
            );
            let verdict = pid.and_then(|pid| current_shutdown_verdict(&tail, pid));
            let alive = self.server_alive();
            let deadline = self.database_shutdown_deadline.expect("deadline");
            let clean = verdict == Some(ShutdownVerdict::Clean) && !alive;
            let failed = verdict == Some(ShutdownVerdict::Failed) || (!alive && verdict.is_none());
            if clean {
                self.database_shutdown_deadline = None;
                self.database_shutdown_pid = None;
                let confirm = self.database_reset_confirm.take().unwrap_or_default();
                let admin_password = self.database_reset_admin_password.take();
                self.spawn_database_admin(
                    &[
                        "--database-reset".to_string(),
                        "--confirm".to_string(),
                        confirm,
                    ],
                    true,
                    admin_password,
                );
            } else if failed || now >= deadline {
                self.database_shutdown_deadline = None;
                self.database_reset_confirm = None;
                self.database_reset_admin_password = None;
                self.database_admin_secret = None;
                self.database_shutdown_pid = None;
                self.database_status = "error".to_string();
                self.database_detail =
                    "Reset refused: the game server did not shut down cleanly".to_string();
                let detail = self.database_detail.clone();
                self.log_hub(&detail);
            }
        }
        let Some(pid) = self.database_pid else {
            return;
        };
        if let Some(exit) = self.backend.try_wait(pid) {
            self.finish_database_process(pid, Some(exit));
        } else if !self.backend.is_alive(pid) {
            self.finish_database_process(pid, None);
        }
    }

    fn finish_database_process(&mut self, pid: u32, exit: Option<i32>) {
        let follow = self.database_follow_status;
        self.database_pid = None;
        self.database_follow_status = false;
        let Some(exit) = exit else {
            let kind = if follow {
                "Database operation"
            } else {
                "Database check"
            };
            self.database_status = "error".to_string();
            self.database_detail = format!("{kind} pid {pid} ended without a result");
            let detail = self.database_detail.clone();
            self.log_hub(&detail);
            self.database_admin_secret = None;
            return;
        };
        let log = std::fs::read_to_string(self.database_log_path()).unwrap_or_default();
        let chain = self.apply_database_log(pid, &log, exit, follow);
        self.database_admin_secret = None;
        if follow && chain {
            self.spawn_database_admin(&["--database-status".to_string()], false, None);
        }
    }

    /// Returns whether a Create, Reset, or Add User result is known and may be followed by status.
    fn apply_database_log(&mut self, pid: u32, log: &str, exit: i32, follow: bool) -> bool {
        let mut status = None;
        let mut detail = None;
        let mut outcome = None;
        for line in log.lines() {
            if let Some(rest) = line.split("status=").nth(1) {
                status = rest.split_whitespace().next().map(str::to_string);
            }
            if let Some(rest) = line.split("create=").nth(1) {
                outcome = rest.split_whitespace().next().map(str::to_string);
            }
            if let Some(rest) = line.split("reset=").nth(1) {
                outcome = rest.split_whitespace().next().map(str::to_string);
            }
            if line.contains("user=added") {
                outcome = Some("added".to_string());
            }
            if line.contains("PURGATORY database detail:")
                || line.contains("PURGATORY database error:")
            {
                detail = Some(
                    line.split_once(':')
                        .map(|(_, text)| text.trim().to_string())
                        .unwrap_or_else(|| line.to_string()),
                );
            }
            if line.contains("database is absent") || line.contains("present=false") {
                self.database_status = "missing".to_string();
            }
        }
        let known_status = status
            .as_deref()
            .is_some_and(|value| matches!(value, "ready" | "missing" | "error"));
        let known_outcome = outcome.as_deref().is_some_and(|value| {
            matches!(value, "created" | "already_initialized" | "reset" | "added")
        });
        if known_status {
            self.database_status = status.clone().expect("status");
        } else if exit != 0 || !known_outcome {
            self.database_status = "error".to_string();
        } else {
            self.database_status = "unknown".to_string();
        }
        let kind = if follow {
            "Database operation"
        } else {
            "Database check"
        };
        if let Some(detail) = detail {
            self.database_detail = self.redact_secrets(&detail);
        } else if !known_status && !known_outcome {
            self.database_detail = format!("{kind} pid {pid} ended without a result");
        } else if exit != 0 {
            self.database_detail = "Database operation failed".to_string();
        } else if known_outcome {
            self.database_detail = format!(
                "Database operation pid {pid} reported {}",
                outcome.unwrap_or_default()
            );
        } else {
            self.database_detail.clear();
        }
        self.log_hub(&format!(
            "{kind} pid {pid} finished status={} {}",
            self.database_status, self.database_detail
        ));
        exit == 0 && known_outcome && self.database_status != "error"
    }

    fn fail_server_or_validation(&mut self, reason: &str) {
        if self.validation_is_active() {
            self.finish_validation(
                ValidationState::OrchestrationFailed,
                Some(reason.to_string()),
            );
        } else if self.load_is_active() {
            self.finish_load(LoadState::OrchestrationFailed, Some(reason.to_string()));
        } else {
            self.clear_job();
        }
    }

    fn start_build(
        &mut self,
        cargo: PathBuf,
        packages: &[&str],
        reason: BuildReason,
        job_id: JobId,
        now: Instant,
    ) -> bool {
        self.start_build_with_profile(cargo, packages, reason, job_id, self.paths.profile, now)
    }

    fn start_build_with_profile(
        &mut self,
        cargo: PathBuf,
        packages: &[&str],
        reason: BuildReason,
        job_id: JobId,
        profile: BuildProfile,
        _now: Instant,
    ) -> bool {
        if let Some(build) = &self.build {
            self.log_hub(&format!(
                "Build already running ({})",
                build.reason.as_str()
            ));
            return false;
        }
        let mut args = vec!["build".to_string()];
        if profile.cargo_release_flag() {
            args.push("--release".to_string());
        }
        for pkg in packages {
            args.push("-p".to_string());
            args.push((*pkg).to_string());
        }
        // Cargo target-selection flags apply to every selected package. Adding
        // `--bin purgatory-load` to the mixed server+load build would therefore
        // skip the server binary and leave a stale purgatory-server.exe in place.
        // Narrow the bin selector to the load-only build used by probe prep.
        if packages == [LOAD_PACKAGE] {
            args.push("--bin".to_string());
            args.push(LOAD_BIN.to_string());
        }
        let spec = SpawnSpec {
            program: cargo,
            args,
            cwd: self.paths.root.clone(),
            env: self.child_env(),
            env_remove: inherited_database_keys(),
            log_name: "cargo",
            ui_pump: true,
            lifetime: ProcessLifetime::Session,
        };
        match self
            .backend
            .spawn(spec, &self.incoming, &self.paths.dev_log_dir())
        {
            Ok(pid) => {
                self.build = Some(BuildSlot {
                    pid,
                    job_id,
                    reason,
                    packages: packages.iter().map(|p| (*p).to_string()).collect(),
                });
                self.log_hub(&format!(
                    "Building {} ({}) reason={}",
                    packages.join(","),
                    profile.as_str(),
                    reason.as_str()
                ));
                true
            }
            Err(e) => {
                self.log_hub(&format!("Failed to start cargo: {e}"));
                false
            }
        }
    }

    /// Profile of the tracked server binary (debug/release), used to pick a matching probe.
    fn profile_for_tracked_server(&self) -> BuildProfile {
        let Some(tracked) = &self.tracked else {
            return self.paths.profile;
        };
        let path = tracked.exe_path.to_string_lossy().to_lowercase();
        if path.contains("\\release\\") || path.contains("/release/") {
            BuildProfile::Release
        } else if path.contains("\\debug\\") || path.contains("/debug/") {
            BuildProfile::Debug
        } else {
            self.paths.profile
        }
    }

    /// Prefer `purgatory-load` beside the tracked server so release servers are not probed
    /// with a Hub-debug load binary (protocol skew / stale binary).
    fn load_exe_for_probe(&self) -> PathBuf {
        if let Some(tracked) = &self.tracked
            && let Some(parent) = tracked.exe_path.parent()
        {
            let sibling = parent.join(crate::paths::exe_name(LOAD_STEM));
            if sibling.is_file() {
                return sibling;
            }
        }
        self.paths.load_exe()
    }

    fn probe_binary_stale_vs_server(&self) -> bool {
        let Some(tracked) = &self.tracked else {
            return false;
        };
        let probe = self.load_exe_for_probe();
        if !probe.is_file() {
            return true;
        }
        // Joint StartServer/StartWorld already built load with the server. Cargo may
        // write the server exe after the probe in the same invocation; that mtime
        // ordering alone must not force a second probe-only rebuild.
        if self.probe_co_built_with_server {
            return false;
        }
        let Ok(probe_mtime) = std::fs::metadata(&probe).and_then(|m| m.modified()) else {
            return false;
        };
        let Ok(server_mtime) = std::fs::metadata(&tracked.exe_path).and_then(|m| m.modified())
        else {
            return false;
        };
        probe_mtime < server_mtime
    }

    fn ensure_probe_binary(&mut self, now: Instant) -> bool {
        let probe = self.load_exe_for_probe();
        let missing = !probe.is_file();
        let needs = missing || self.probe_binary_stale_vs_server();
        if !needs {
            return true;
        }
        if self.build.is_some() {
            return false;
        }
        let Some(cargo) = self.cargo_path.clone() else {
            return false;
        };
        let profile = self.profile_for_tracked_server();
        let id = self.job_id().unwrap_or_else(|| self.alloc_job());
        if !self.validation_is_active() && !self.load_is_active() {
            self.set_running(id, JobOp::Build);
        }
        if missing {
            self.probe_co_built_with_server = false;
        }
        if self.probe_binary_stale_vs_server() && probe.is_file() {
            self.log_hub(&format!(
                "Probe binary older than server; rebuilding {} ({})",
                LOAD_PACKAGE,
                profile.as_str()
            ));
        }
        self.start_build_with_profile(
            cargo,
            &[LOAD_PACKAGE],
            BuildReason::ProbePrep,
            id,
            profile,
            now,
        );
        false
    }

    fn start_server_process(&mut self, now: Instant) {
        let exe = self.paths.server_exe();
        if !exe.is_file() {
            self.set_state(
                ServerState::Failed,
                Some("server executable missing after build"),
            );
            self.fail_server_or_validation("server executable missing after build");
            return;
        }
        if self.server_alive() {
            self.set_state(ServerState::Starting, None);
            return;
        }
        self.dev_admin_token = Some(purgatory_common::DevAdminToken::generate());
        let spec = SpawnSpec {
            program: exe.clone(),
            args: Vec::new(),
            cwd: self.paths.root.clone(),
            env: self.server_launch_env(),
            env_remove: vec![
                "PURGATORY_DATABASE_MIGRATION_URL".to_string(),
                "PURGATORY_DATABASE_ADMIN_URL".to_string(),
            ],
            log_name: "server",
            ui_pump: false,
            lifetime: ProcessLifetime::Detached,
        };
        match self
            .backend
            .spawn(spec, &self.incoming, &self.paths.dev_log_dir())
        {
            Ok(pid) => {
                if !self.validation_is_active() && !self.load_is_active() {
                    let id = self.job_id().unwrap_or_else(|| self.alloc_job());
                    self.set_running(id, JobOp::Start);
                }
                self.tracked = Some(TrackedProcess {
                    pid,
                    origin: ProcessOrigin::Spawned,
                    exe_path: exe.clone(),
                    slot: 0,
                    stopped: false,
                });
                self.seen_alive = true;
                self.connection = CheckStatus::Unknown;
                self.connection_reason.clear();
                self.metrics_ok = false;
                self.metrics_seen_ok = false;
                self.set_state(ServerState::Starting, None);
                self.log_hub(&format!("Starting server (debug) EXE={}", exe.display()));
            }
            Err(e) => {
                self.dev_admin_token = None;
                self.set_state(
                    ServerState::Failed,
                    Some(&format!("server executable failed to start: {e}")),
                );
                self.fail_server_or_validation(&format!("server executable failed to start: {e}"));
            }
        }
        let _ = now;
    }

    fn start_probe(&mut self, now: Instant) -> bool {
        if let Some(pid) = self.probe_pid
            && self.backend.is_alive(pid)
        {
            return true;
        }
        let exe = self.load_exe_for_probe();
        if !exe.is_file() {
            self.connection = CheckStatus::Fail;
            self.connection_reason = format!("probe executable missing: {}", exe.display());
            return false;
        }
        let server = format!("{LISTEN_HOST}:{LISTEN_PORT}");
        let spec = SpawnSpec {
            program: exe.clone(),
            args: vec!["--probe".to_string(), "--server".to_string(), server],
            cwd: self.paths.root.clone(),
            env: self.child_env(),
            env_remove: inherited_database_keys(),
            log_name: "probe",
            ui_pump: false,
            lifetime: ProcessLifetime::Session,
        };
        match self
            .backend
            .spawn(spec, &self.incoming, &self.paths.dev_log_dir())
        {
            Ok(pid) => {
                self.probe_pid = Some(pid);
                self.probe_job_id = self.job_id();
                if !self.probe_logged_start {
                    self.log_hub(&format!(
                        "Connection probe started (dev.probe) EXE={}",
                        exe.display()
                    ));
                    self.probe_logged_start = true;
                }
                true
            }
            Err(e) => {
                self.connection = CheckStatus::Fail;
                self.connection_reason = format!("failed to start probe: {e}");
                let _ = now;
                false
            }
        }
    }

    fn stop_probe(&mut self) {
        if let Some(pid) = self.probe_pid.take() {
            self.backend.kill_tree(pid);
        }
        self.probe_job_id = None;
    }

    fn reset_health(&mut self) {
        self.metrics_ok = false;
        self.metrics_seen_ok = false;
        self.connection = CheckStatus::Unknown;
        self.connection_reason.clear();
        self.listener = ListenerDiag::Unknown;
    }

    fn update_health(&mut self, now: Instant) {
        self.listener = self.health.listener(now);
        match self.health.poll_metrics(now) {
            Some(m) => {
                self.metrics_ok = m.metrics_schema_version >= 1;
                if self.metrics_ok && self.state.uses_live_process() {
                    self.metrics_seen_ok = true;
                }
            }
            None => self.metrics_ok = false,
        }
    }

    fn complete_build_if_exited(&mut self, now: Instant) {
        let Some(build) = &self.build else {
            return;
        };
        let pid = build.pid;
        let job_id = build.job_id;
        let reason = build.reason;
        let packages = build.packages.clone();
        let Some(code) = self.backend.try_wait(pid) else {
            return;
        };
        self.build = None;
        if self.job_id() != Some(job_id)
            && !matches!(
                reason,
                BuildReason::ProbePrep
                    | BuildReason::OpenClient
                    | BuildReason::OpenAnimationLab
                    | BuildReason::Rebuild
            )
        {
            return;
        }
        if code != 0 {
            self.log_hub(&format!("Build FAILED exit={code}"));
            match reason {
                BuildReason::StartServer => {
                    self.set_state(
                        ServerState::Failed,
                        Some(&format!("server build failed (exit {code})")),
                    );
                    self.clear_job();
                }
                BuildReason::ProbePrep => {
                    self.set_state(
                        ServerState::Failed,
                        Some(&format!("probe binary build failed (exit {code})")),
                    );
                    self.clear_job();
                }
                BuildReason::ValidatePrep => {
                    self.finish_validation(
                        ValidationState::OrchestrationFailed,
                        Some(format!("runtime-val-prep failed (exit {code})")),
                    );
                }
                BuildReason::OpenClient => {
                    self.clear_job();
                    if self.paths.client_exe().is_file() {
                        self.log_hub(
                            "Client build failed; launching existing exe (Stop clients first to rebuild)",
                        );
                        self.drain_client_queue_inner(now, true);
                        self.drain_lobby_client(now, true);
                    } else {
                        self.log_hub("Client build failed; queued clients not launched");
                        self.pending_lobby_client = false;
                    }
                }
                BuildReason::Rebuild => {
                    self.log_hub(&format!("Rebuild failed (exit {code})"));
                    self.clear_job();
                }
                BuildReason::OpenAnimationLab => {
                    self.pending_animation_lab = false;
                    self.clear_job();
                    self.log_hub("Animation Lab build failed");
                }
                BuildReason::StartWorld => {
                    self.world
                        .fail_build(format!("world build failed (exit {code})"));
                    self.set_state(
                        ServerState::Failed,
                        Some(&format!("world build failed (exit {code})")),
                    );
                    self.clear_job();
                }
            }
            return;
        }
        self.log_hub("Build OK");
        let included_load = packages.iter().any(|p| p == LOAD_PACKAGE);
        let included_server = packages.iter().any(|p| p == SERVER_PACKAGE);
        if (included_load && included_server) || (reason == BuildReason::ProbePrep && included_load)
        {
            self.probe_co_built_with_server = true;
        } else if included_server && !included_load {
            self.probe_co_built_with_server = false;
        }
        match reason {
            BuildReason::StartServer => self.start_server_process(now),
            BuildReason::ProbePrep => {}
            BuildReason::ValidatePrep => self.begin_print_server_env(now),
            BuildReason::OpenClient => {
                self.clear_job();
                self.drain_client_queue_inner(now, true);
                self.drain_lobby_client(now, true);
            }
            BuildReason::OpenAnimationLab => {
                self.clear_job();
                if self.pending_animation_lab {
                    self.pending_animation_lab = false;
                    let _ = self.spawn_animation_lab();
                }
            }
            BuildReason::Rebuild => {
                self.clear_job();
                self.log_hub("Rebuild finished");
            }
            BuildReason::StartWorld => self.world.note_built(),
        }
    }

    fn format_readiness_failure(&self, reason: &str) -> String {
        let alive = if self.tracked.is_some() { "yes" } else { "no" };
        let health = if self.metrics_ok { "yes" } else { "no" };
        format!(
            "Server readiness failed: process alive: {alive}; listener: {}; metrics: {health}; QUIC probe: {}; reason: {reason}",
            self.listener.as_ui(),
            self.connection.as_ui()
        )
    }

    pub(crate) fn run_lifecycle(&mut self, now: Instant) {
        self.refresh_phase78_gate_isolation();
        self.complete_build_if_exited(now);
        if self.world.drives() {
            self.poll_world(now);
            return;
        }
        self.complete_validation_harness_if_exited();
        self.complete_load_harness_if_exited();
        let alive = self.server_alive();
        self.update_health(now);

        if self.state == ServerState::Stopping {
            if !alive {
                self.clear_tracked_server();
                self.seen_alive = false;
                self.set_state(ServerState::Stopped, None);
                self.reset_health();
                let rv_restart = self.validation_restart_after_stop;
                self.validation_restart_after_stop = false;
                if rv_restart && self.validation_is_active() {
                    self.set_validation_phase(ValidationState::WaitingForReady);
                    self.start_server_process(now);
                    return;
                }
                let load_restart = self.load_restart_after_stop;
                self.load_restart_after_stop = false;
                if load_restart && self.load_is_active() {
                    self.set_load_phase(LoadState::WaitingForReady);
                    self.start_server_process(now);
                    return;
                }
                self.clear_job();
                let restart = self.restart_after_stop;
                self.restart_after_stop = false;
                if restart {
                    self.request_start(now);
                }
            }
            return;
        }

        if self.state.uses_live_process() && !alive {
            self.stop_probe();
            if self.seen_alive {
                self.set_state(
                    ServerState::Failed,
                    Some("server process exited unexpectedly"),
                );
                self.clear_pending_clients_for_server_failure("server process exited unexpectedly");
            } else {
                self.log_hub("No live workspace server; not treating as unexpected exit");
                self.set_state(ServerState::Stopped, None);
                self.reset_health();
            }
            self.clear_tracked_server();
            self.seen_alive = false;
            if self.validation_is_active() {
                self.finish_validation(
                    ValidationState::OrchestrationFailed,
                    Some("server process exited unexpectedly".to_string()),
                );
            } else if self.load_is_active() {
                self.finish_load(
                    LoadState::OrchestrationFailed,
                    Some("server process exited unexpectedly".to_string()),
                );
            } else {
                self.clear_job();
            }
            return;
        }

        if self.state == ServerState::Building {
            return;
        }

        if self.state == ServerState::Starting {
            if !self.ensure_probe_binary(now) {
                return;
            }
            if self
                .build
                .as_ref()
                .is_some_and(|b| b.reason == BuildReason::ProbePrep)
            {
                return;
            }
            if !self.validation_is_active() && !self.load_is_active() {
                let id = self.job_id().unwrap_or_else(|| self.alloc_job());
                self.set_running(id, JobOp::Probe);
            }
            self.set_state(ServerState::Verifying, None);
            self.verify_started_at = Some(now);
            self.probe_logged_start = false;
            self.probe_logged_fail = false;
            self.probe_next_at = now;
            let _ = self.start_probe(now);
            return;
        }

        if self.state == ServerState::Verifying {
            let elapsed = self
                .verify_started_at
                .map(|t| now.saturating_duration_since(t))
                .unwrap_or_default();
            if elapsed > READY_TIMEOUT {
                self.stop_probe();
                self.connection = CheckStatus::Fail;
                let last_probe = self.connection_reason.trim().to_string();
                let reason = if last_probe.is_empty() {
                    format!("readiness timed out after {}s", READY_TIMEOUT.as_secs())
                } else {
                    format!(
                        "readiness timed out after {}s; last probe: {last_probe}",
                        READY_TIMEOUT.as_secs()
                    )
                };
                self.connection_reason = if last_probe.is_empty() {
                    "timed out".to_string()
                } else {
                    last_probe
                };
                let msg = self.format_readiness_failure(&reason);
                self.set_state(ServerState::Failed, Some(&msg));
                self.clear_pending_clients_for_server_failure("server readiness timed out");
                if self.validation_is_active() {
                    self.finish_validation(ValidationState::OrchestrationFailed, Some(msg.clone()));
                } else {
                    self.clear_job();
                }
                return;
            }
            if self.probe_pid.is_none() {
                if now < self.probe_next_at {
                    return;
                }
                let _ = self.start_probe(now);
                return;
            }
            let pid = self.probe_pid.unwrap();
            let Some(code) = self.backend.try_wait(pid) else {
                return;
            };
            let job_ok = self.probe_job_id == self.job_id();
            self.probe_pid = None;
            if !job_ok {
                return;
            }
            if code == 0 {
                self.connection = CheckStatus::Pass;
                self.connection_reason.clear();
                self.probe_prep_attempted = false;
                self.set_state(ServerState::Ready, None);
                let keep_job =
                    self.maybe_spawn_validation_harness() || self.maybe_spawn_load_harness();
                if !keep_job {
                    self.clear_job();
                }
            } else {
                let detail = self
                    .last_probe_log_line()
                    .unwrap_or_else(|| format!("probe exit {code}"));
                let stale_cli = code == 2;
                let protocol_skew = Self::probe_detail_indicates_protocol_skew(&detail);
                if protocol_skew && !self.probe_prep_attempted {
                    self.probe_prep_attempted = true;
                    self.log_hub(&format!(
                        "Probe/server protocol skew ({detail}); restarting and rebuilding server + probe"
                    ));
                    let _ = self.request_restart(now);
                    return;
                }
                if stale_cli && !self.probe_prep_attempted {
                    self.probe_prep_attempted = true;
                    self.log_hub(
                        "Probe binary rejected --probe (exit 2); rebuilding purgatory-bot-client",
                    );
                    self.set_state(ServerState::Starting, None);
                    if let Some(cargo) = self.cargo_path.clone() {
                        let id = self.job_id().unwrap_or_else(|| self.alloc_job());
                        if !self.validation_is_active() && !self.load_is_active() {
                            self.set_running(id, JobOp::Build);
                        }
                        let profile = self.profile_for_tracked_server();
                        let _ = self.start_build_with_profile(
                            cargo,
                            &[LOAD_PACKAGE],
                            BuildReason::ProbePrep,
                            id,
                            profile,
                            now,
                        );
                    }
                    return;
                }
                if !self.probe_logged_fail {
                    self.log_hub(&format!(
                        "Probe unsuccessful ({detail}); retrying until Ready timeout"
                    ));
                    self.probe_logged_fail = true;
                }
                self.connection = CheckStatus::Fail;
                self.connection_reason = detail;
                self.probe_next_at = now + PROBE_RETRY;
            }
            return;
        }

        if self.state == ServerState::Ready {
            self.drain_client_queue(now);
            if self
                .load
                .as_ref()
                .is_some_and(|j| j.phase == LoadState::WaitingForReady && j.harness_pid.is_none())
            {
                let _ = self.maybe_spawn_load_harness();
            }
            if self.metrics_seen_ok && !self.metrics_ok && self.connection == CheckStatus::Pass {
                self.set_state(
                    ServerState::Degraded,
                    Some("metrics health lost after Ready"),
                );
            }
            return;
        }

        if self.state == ServerState::Degraded && self.metrics_ok {
            self.set_state(ServerState::Ready, None);
        }

        self.recovery_scan(now);
    }

    fn remember_intentional_stop(&mut self, pid: u32) {
        let start_time_secs = self
            .backend
            .process_identity(pid)
            .map(|id| id.start_time_secs)
            .unwrap_or(0);
        self.suppressed_recovery.retain(|entry| entry.pid != pid);
        self.suppressed_recovery.push(SuppressedRecovery {
            pid,
            start_time_secs,
        });
    }

    fn prune_suppressed_recovery(&mut self) {
        let live: Vec<(u32, u64)> = self
            .suppressed_recovery
            .iter()
            .filter_map(|entry| {
                let identity = self.backend.process_identity(entry.pid)?;
                if entry.start_time_secs != 0
                    && identity.start_time_secs != 0
                    && entry.start_time_secs != identity.start_time_secs
                {
                    return None;
                }
                Some((entry.pid, entry.start_time_secs))
            })
            .collect();
        self.suppressed_recovery = live
            .into_iter()
            .map(|(pid, start_time_secs)| SuppressedRecovery {
                pid,
                start_time_secs,
            })
            .collect();
    }

    fn is_suppressed_recovery(&mut self, pid: u32) -> bool {
        self.prune_suppressed_recovery();
        self.suppressed_recovery
            .iter()
            .any(|entry| entry.pid == pid)
    }

    fn startup_recovery(&mut self, now: Instant) {
        if self.phase78_gate_owns_ladder() || self.world.prefers_multi() {
            return;
        }
        self.prune_suppressed_recovery();
        let mut servers = self.workspace_game_servers();
        servers.retain(|server| !self.is_suppressed_recovery(server.pid));
        if servers.len() > 1 {
            let keep = servers.remove(0);
            for extra in servers {
                self.log_hub(&format!(
                    "Stopping extra workspace server pid {}",
                    extra.pid
                ));
                self.remember_intentional_stop(extra.pid);
                self.backend.kill_tree(extra.pid);
            }
            servers = vec![keep];
        }
        if servers.len() == 1 && !self.server_alive() {
            self.adopt_server(servers[0].clone(), now);
        }
    }

    fn recovery_scan(&mut self, now: Instant) {
        if let Some(last) = self.last_recovery
            && now.saturating_duration_since(last) < RECOVERY_INTERVAL
        {
            return;
        }
        self.last_recovery = Some(now);
        if self.phase78_gate_owns_ladder() || self.world.prefers_multi() {
            return;
        }
        if self.state != ServerState::Stopped && self.state != ServerState::Failed {
            return;
        }
        if self.server_alive() {
            return;
        }
        self.prune_suppressed_recovery();
        let servers: Vec<_> = self
            .workspace_game_servers()
            .into_iter()
            .filter(|server| !self.is_suppressed_recovery(server.pid))
            .collect();
        if servers.len() == 1 {
            self.adopt_server(servers[0].clone(), now);
        }
    }

    fn adopt_server(&mut self, found: crate::process::DiscoveredProcess, _now: Instant) {
        // An adopted server was not started by this Hub, so no token is known.
        self.dev_admin_token = None;
        self.tracked = Some(TrackedProcess {
            pid: found.pid,
            origin: ProcessOrigin::Adopted,
            exe_path: found.exe_path.clone(),
            slot: 0,
            stopped: false,
        });
        // Do not set seen_alive here. A scan hit can vanish or be a reused PID
        // before the first lifecycle tick; that is Stopped, not unexpected exit.
        self.connection = CheckStatus::Unknown;
        self.metrics_ok = false;
        self.metrics_seen_ok = false;
        let id = self.alloc_job();
        self.set_running(id, JobOp::Start);
        self.set_state(ServerState::Starting, None);
        self.log_hub(&format!(
            "Adopted workspace server pid {} ({}); verifying (process exists is not Ready)",
            found.pid,
            found.exe_path.display()
        ));
    }

    pub(crate) fn shutdown_session_jobs(&mut self) {
        if let Some(pid) = self.validation.as_ref().and_then(|v| v.harness_pid) {
            self.backend.kill_tree(pid);
            if let Some(job) = &mut self.validation {
                job.harness_pid = None;
            }
        }
        if let Some(pid) = self.load.as_ref().and_then(|v| v.harness_pid) {
            self.backend.kill_tree(pid);
            if let Some(job) = &mut self.load {
                job.harness_pid = None;
            }
        }
        if let Some(pid) = self.probe_pid.take() {
            self.backend.kill_tree(pid);
        }
        if let Some(build) = self.build.take() {
            self.backend.kill_tree(build.pid);
        }
        for c in &self.clients {
            self.backend.detach(c.pid);
        }
        if let Some(tracked) = &self.tracked {
            self.backend.detach(tracked.pid);
        }
    }

    fn redact_many(&self, lines: Vec<String>) -> Vec<String> {
        lines
            .into_iter()
            .map(|line| self.redact_secrets(&line))
            .collect()
    }

    fn redact_secrets(&self, text: &str) -> String {
        let mut text = if let Some(config) = &self.local_database {
            config.redact(text)
        } else {
            purgatory_persistence::redact_connection_text(text)
        };
        let mut extras = Vec::new();
        if let Some(secret) = &self.database_admin_secret {
            extras.push(secret.as_str());
        }
        if let Some(secret) = &self.database_reset_admin_password {
            extras.push(secret.as_str());
        }
        extras.sort_by_key(|secret| std::cmp::Reverse(secret.len()));
        extras.dedup();
        if let Some(token) = self.world.secret_token() {
            extras.push(token);
        }
        for secret in extras {
            if secret.len() >= 4 {
                text = text.replace(secret, "[redacted]");
            }
        }
        text
    }

    fn database_process_env(
        &self,
        args: &[String],
        admin_password: Option<&str>,
    ) -> Result<DatabaseLaunch, String> {
        let Some(config) = &self.local_database else {
            return Err(self.database_config_error.clone().unwrap_or_else(|| {
                "Local database configuration is missing: config/local/database.env".into()
            }));
        };
        let mut env = self.child_env();
        if args.iter().any(|arg| arg == "--database-status") {
            env.extend(config.runtime_env());
            return Ok((
                env,
                vec![
                    "PURGATORY_DATABASE_MIGRATION_URL".to_string(),
                    "PURGATORY_DATABASE_ADMIN_URL".to_string(),
                ],
            ));
        }
        if args.iter().any(|arg| arg == "--database-add-user") {
            env.extend(config.migration_env());
            return Ok((env, vec!["PURGATORY_DATABASE_ADMIN_URL".to_string()]));
        }
        let password = admin_password.unwrap_or("");
        if password.is_empty() {
            return Err(
                "Enter the PostgreSQL administrator password. Create and Reset do not read it from config/local/database.env"
                    .into(),
            );
        }
        let admin = config.admin_env(password).map_err(|err| err.to_string())?;
        env.extend(admin);
        Ok((env, Vec::new()))
    }

    fn world_context(&self) -> WorldLaunchContext {
        let mut env = self.child_env();
        if let Some(config) = &self.local_database {
            env.extend(config.runtime_env());
        }
        WorldLaunchContext {
            root: self.paths.root.clone(),
            log_dir: self.paths.dev_log_dir(),
            server_exe: self.paths.server_exe(),
            director_exe: self.paths.director_exe(),
            lobby_exe: self.paths.lobby_exe(),
            auth_exe: self.paths.auth_exe(),
            env,
            // Start World provisions its own signing key.
            auth_configured: true,
        }
    }

    fn set_world_launch(
        &mut self,
        topology: WorldTopology,
        channels: u32,
        capacity: u32,
    ) -> CommandOutcome {
        let config = crate::world::WorldLaunchConfig {
            topology,
            channels,
            capacity,
        };
        match self.world.set_config(config, &self.paths.dev_log_dir()) {
            Ok(()) => {
                self.log_hub(&format!(
                    "Server Configuration: {}  channels={}  capacity={}",
                    self.world.config().topology.as_str(),
                    self.world.config().channels,
                    self.world.config().capacity
                ));
                CommandOutcome::Accepted
            }
            Err(err) => {
                self.log_hub(&err);
                CommandOutcome::Ignored
            }
        }
    }

    fn request_start_world(&mut self, now: Instant) -> CommandOutcome {
        if let Some(reason) = self.database_config_error.clone() {
            self.log_hub(&format!("Start refused: {reason}"));
            return CommandOutcome::Ignored;
        }
        if !self.database_admits_gameplay() {
            self.log_hub("Start refused until the local database is Ready");
            return CommandOutcome::Ignored;
        }
        if self.phase78_gate_owns_ladder() {
            self.log_hub("Multi-channel start refused while a Phase 7.8 gate owns ladder servers");
            return CommandOutcome::Ignored;
        }
        if self.server_alive() {
            self.log_hub("Stop the single server before starting a multi-channel world");
            return CommandOutcome::Ignored;
        }
        if !self.world.can_start() {
            self.log_hub("A multi-channel world is already running");
            return CommandOutcome::Ignored;
        }
        let Some(cargo) = self.cargo_path.clone() else {
            self.log_hub("cargo is not on PATH");
            return CommandOutcome::Ignored;
        };
        let ctx = self.world_context();
        let packages = self.world.packages(&ctx);
        self.world.mark_building();
        let id = self.alloc_job();
        self.set_running(id, JobOp::Build);
        self.set_state(ServerState::Building, None);
        self.log_hub("Building the server and World Director once for every channel");
        if !self.start_build(cargo, &packages, BuildReason::StartWorld, id, now) {
            self.world.fail_build("could not start cargo".into());
            self.set_state(ServerState::Failed, Some("could not start cargo"));
            self.clear_job();
            return CommandOutcome::Ignored;
        }
        CommandOutcome::Accepted
    }

    fn request_stop_world(&mut self, now: Instant) -> CommandOutcome {
        self.abort_validation(
            ValidationState::Cancelled,
            "world stop cleared Runtime Validation",
        );
        self.abort_load(LoadState::Cancelled, "world stop cleared Load Test");
        if let Some(build) = self.build.take() {
            self.backend.kill_tree(build.pid);
        }
        self.world.begin_stop(now, false);
        self.poll_world(now);
        CommandOutcome::Accepted
    }

    fn request_restart_world(&mut self, now: Instant) -> CommandOutcome {
        if self.world.can_stop() {
            self.abort_validation(
                ValidationState::Cancelled,
                "world restart cleared Runtime Validation",
            );
            self.abort_load(LoadState::Cancelled, "world restart cleared Load Test");
            if let Some(build) = self.build.take() {
                self.backend.kill_tree(build.pid);
            }
            self.world.begin_stop(now, true);
            self.poll_world(now);
            return CommandOutcome::Accepted;
        }
        self.request_start_world(now)
    }

    fn restart_world_service(&mut self, key: WorldServiceKey) -> CommandOutcome {
        if key == WorldServiceKey::Lobby {
            return match self.world.request_lobby_restart() {
                Ok(()) => {
                    self.log_hub("Restarting Lobby");
                    CommandOutcome::Accepted
                }
                Err(err) => {
                    self.log_hub(&err);
                    CommandOutcome::Ignored
                }
            };
        }
        let WorldServiceKey::Channel(id) = key else {
            self.log_hub("Only a channel or the Lobby can be restarted on its own");
            return CommandOutcome::Ignored;
        };
        match self.world.request_channel_restart(id) {
            Ok(()) => {
                self.log_hub(&format!("Restarting Channel {id}"));
                CommandOutcome::Accepted
            }
            Err(err) => {
                self.log_hub(&err);
                CommandOutcome::Ignored
            }
        }
    }

    fn stop_world_service(&mut self, key: WorldServiceKey) -> CommandOutcome {
        if key != WorldServiceKey::Lobby {
            self.log_hub("Only the Lobby can be stopped without stopping the world");
            return CommandOutcome::Ignored;
        }
        match self.world.request_lobby_stop() {
            Ok(()) => {
                self.log_hub("Stopping Lobby");
                CommandOutcome::Accepted
            }
            Err(err) => {
                self.log_hub(&err);
                CommandOutcome::Ignored
            }
        }
    }

    fn poll_world(&mut self, now: Instant) {
        let ctx = self.world_context();
        let mut world = std::mem::take(&mut self.world);
        world.poll(now, &mut self.backend, &self.incoming, &ctx);
        let logs = world.take_logs();
        let state = world.aggregate_state();
        let failure = world.failure_message();
        let start = world.take_pending_start();
        self.world = world;
        for line in logs {
            self.log_hub(&line);
        }
        if !matches!(state, ServerState::Failed | ServerState::Degraded) {
            self.last_failure = None;
        }
        let reason = if matches!(state, ServerState::Failed | ServerState::Degraded) {
            failure.as_deref()
        } else {
            None
        };
        self.set_state(state, reason);
        if state == ServerState::Ready {
            self.drain_client_queue(now);
        }
        if start {
            let _ = self.request_start_world(now);
        }
    }
}

impl<B: ProcessBackend, H: HealthSource> Drop for HubSession<B, H> {
    fn drop(&mut self) {
        self.shutdown_session_jobs();
    }
}

type DatabaseLaunch = (Vec<(String, String)>, Vec<String>);

fn inherited_database_keys() -> Vec<String> {
    vec![
        "PURGATORY_DATABASE_URL".to_string(),
        "PURGATORY_DATABASE_MIGRATION_URL".to_string(),
        "PURGATORY_DATABASE_ADMIN_URL".to_string(),
    ]
}

fn load_local_database(
    root: &std::path::Path,
) -> (
    Option<purgatory_persistence::LocalDatabaseConfig>,
    Option<String>,
) {
    let path = root.join(purgatory_persistence::LOCAL_DATABASE_FILE);
    if !path.is_file() {
        return (
            None,
            Some("Local database configuration is missing: config/local/database.env".to_string()),
        );
    }
    match purgatory_persistence::LocalDatabaseConfig::load(&path) {
        Ok(config) => (Some(config), None),
        Err(err) => (
            None,
            Some(format!("Local database configuration is invalid: {err}")),
        ),
    }
}

fn exe_paths_match(a: &std::path::Path, b: &std::path::Path) -> bool {
    a.to_string_lossy()
        .eq_ignore_ascii_case(&b.to_string_lossy())
}

fn open_explorer(path: &std::path::Path) {
    #[cfg(windows)]
    {
        let _ = std::process::Command::new("explorer.exe").arg(path).spawn();
    }
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open").arg(path).spawn();
    }
    #[cfg(all(not(windows), not(target_os = "macos")))]
    {
        let _ = std::process::Command::new("xdg-open").arg(path).spawn();
    }
}

/// `sh -c` wrapper that runs `program args...` with stdout and stderr
/// truncated into `log`, for Hub-launched jobs that have no console window on
/// macOS/Linux.
#[cfg(not(windows))]
fn logged_unix_command(
    log: &std::path::Path,
    program: &std::path::Path,
    args: &[&std::path::Path],
) -> (PathBuf, Vec<String>) {
    let mut sh_args = vec![
        "-c".to_string(),
        r#"log="$1"; shift; exec "$@" >"$log" 2>&1"#.to_string(),
        "sh".to_string(),
        log.display().to_string(),
        program.display().to_string(),
    ];
    sh_args.extend(args.iter().map(|arg| arg.display().to_string()));
    (PathBuf::from("sh"), sh_args)
}

fn exe_appears_locked(path: &std::path::Path) -> bool {
    if !path.is_file() {
        return false;
    }
    std::fs::OpenOptions::new().append(true).open(path).is_err()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::FakeProcessBackend;

    #[test]
    fn multiplayer_test_mode_is_four_slots_and_ordinary_launch_is_one() {
        assert_eq!(accepted_client_launches(false, 0, 3), 1);
        assert_eq!(accepted_client_launches(false, 1, 1), 0);
        assert_eq!(accepted_client_launches(true, 0, 4), 4);
        assert_eq!(accepted_client_launches(true, 3, 4), 1);
        assert_eq!(accepted_client_launches(true, 4, 1), 0);
        let grant = new_multiplayer_grant();
        assert!(grant.len() >= 32);
        assert!(grant.bytes().all(|byte| byte.is_ascii_alphanumeric()));
    }

    use crate::config::ACTIVITY_LOG_CAP;
    use crate::health::FakeHealthSource;
    use crate::paths::exe_name;
    use crate::process::{CheckStatus, DiscoveredProcess, ProcessLifetime};
    use std::fs;
    use std::time::Duration;

    const TEST_DATABASE_FILE: &str = r#"
PURGATORY_DATABASE_URL=postgresql://purgatory_dev:runtime-secret-value@127.0.0.1:5432/Purgatory_dev?sslmode=disable
PURGATORY_DATABASE_MIGRATION_URL=postgresql://purgatory_migrator:migration-secret-value@127.0.0.1:5432/Purgatory_dev?sslmode=disable
PURGATORY_DATABASE_SCHEMA=purgatory_game
PURGATORY_DEPLOYMENT_ID=purgatory-dev
PURGATORY_DATABASE_ADMIN_USER=postgres
"#;

    fn test_root(tag: &str) -> WorkspacePaths {
        let dir =
            std::env::temp_dir().join(format!("purgatory-dev-hub-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("target").join("debug")).unwrap();
        fs::write(dir.join("PHASE"), "6G\n").unwrap();
        fs::write(dir.join("VERSION"), "13.1.0\n").unwrap();
        fs::write(
            dir.join("Cargo.toml"),
            "[workspace.package]\nversion = \"0.1.0\"\n",
        )
        .unwrap();
        fs::create_dir_all(dir.join("logs").join("dev-tools")).unwrap();
        fs::write(
            dir.join("target")
                .join("debug")
                .join(exe_name("purgatory-server")),
            b"",
        )
        .unwrap();
        fs::write(
            dir.join("target")
                .join("debug")
                .join(exe_name("purgatory-load")),
            b"",
        )
        .unwrap();
        fs::write(
            dir.join("target")
                .join("debug")
                .join(exe_name("purgatory-client")),
            b"",
        )
        .unwrap();
        fs::write(
            dir.join("target")
                .join("debug")
                .join(exe_name("purgatory-lobby")),
            b"",
        )
        .unwrap();
        fs::create_dir_all(dir.join("config").join("local")).unwrap();
        fs::write(
            dir.join("config").join("local").join("database.env"),
            TEST_DATABASE_FILE,
        )
        .unwrap();
        WorkspacePaths::from_root(dir).unwrap()
    }

    fn spawned_server_processes(log: &[String]) -> usize {
        log.iter()
            .filter(|line| {
                line.split_whitespace()
                    .next()
                    .is_some_and(|name| name.contains("purgatory-server"))
            })
            .count()
    }

    fn harness(
        tag: &str,
        backend: FakeProcessBackend,
        health: FakeHealthSource,
    ) -> (HubSession<FakeProcessBackend, FakeHealthSource>, Instant) {
        let now = Instant::now();
        let paths = test_root(tag);
        let session =
            HubSession::new(paths, backend, health, Some(PathBuf::from("cargo")), now).unwrap();
        (session, now)
    }

    fn drive_to_ready(
        session: &mut HubSession<FakeProcessBackend, FakeHealthSource>,
        mut now: Instant,
    ) -> Instant {
        session.command(HubCommand::Start, now);
        now += LIFECYCLE_FAST;
        session.tick(now);
        now += LIFECYCLE_FAST;
        session.tick(now);
        now += LIFECYCLE_FAST;
        session.tick(now);
        now
    }

    #[test]
    fn multi_channel_startup_does_not_kill_extra_servers() {
        let paths = test_root("multi-no-kill");
        fs::write(
            paths.dev_log_dir().join("world-launch.json"),
            r#"{"topology":"multi","channels":2,"capacity":200}"#,
        )
        .unwrap();
        let mut backend = FakeProcessBackend::new();
        backend.discovered = vec![
            DiscoveredProcess {
                pid: 10,
                exe_path: paths.server_exe(),
                args: Vec::new(),
            },
            DiscoveredProcess {
                pid: 11,
                exe_path: paths.server_exe(),
                args: Vec::new(),
            },
        ];
        let session = HubSession::new(
            paths,
            backend,
            FakeHealthSource::none(),
            Some(PathBuf::from("cargo")),
            Instant::now(),
        )
        .unwrap();
        assert!(
            session.backend.kill_log.is_empty(),
            "multi-channel preference must not kill workspace servers on startup"
        );
        assert_eq!(session.state, ServerState::Stopped);
    }

    #[test]
    fn client_launch_env_points_at_the_director_without_the_service_token() {
        let (session, _) = harness(
            "client-director-env",
            FakeProcessBackend::new(),
            FakeHealthSource::none(),
        );
        let env = session.client_launch_env();
        assert!(
            env.iter().any(|(key, value)| {
                key == "PURGATORY_DIRECTOR_URL" && value == "http://127.0.0.1:7790"
            }),
            "{env:?}"
        );
        assert!(
            env.iter()
                .all(|(key, _)| key != "PURGATORY_DIRECTOR_SERVICE_TOKEN")
        );
        assert!(env.iter().all(|(key, _)| !key.contains("DATABASE")));
    }

    #[test]
    fn simultaneous_clients_get_separate_log_names() {
        assert_eq!(
            HubSession::<FakeProcessBackend, FakeHealthSource>::client_log_name(1),
            "client-1"
        );
        assert_eq!(
            HubSession::<FakeProcessBackend, FakeHealthSource>::client_log_name(2),
            "client-2"
        );
    }

    #[test]
    fn managed_world_owns_auth_reports_health_and_retries_director_once() {
        let (mut session, now) = harness(
            "managed-auth",
            FakeProcessBackend::new(),
            FakeHealthSource::none(),
        );
        for path in [
            session.paths.director_exe(),
            session.paths.auth_exe(),
            session.paths.lobby_exe(),
        ] {
            fs::write(path, b"test").unwrap();
        }
        session.backend.print_env_stdout =
            "PURGATORY_DIRECTOR_PUBLIC_KEYS=d1 public\nPURGATORY_AUTH_PUBLIC_KEYS=k1 auth-public\n"
                .into();
        session.command(
            HubCommand::SetWorldLaunch {
                topology: WorldTopology::Multi,
                channels: 2,
                capacity: 200,
            },
            now,
        );
        let up = || {
            Ok((1..=2)
                .map(|id| crate::world::ListedChannel {
                    id,
                    players: 0,
                    capacity: 200,
                    status: "up".into(),
                })
                .collect())
        };
        session.world.install_test_probes(up(), true);
        session.world.suppress_auth = false;
        session.command(HubCommand::Start, now);
        session.run_lifecycle(now);
        session.run_lifecycle(now + Duration::from_millis(1));
        assert_eq!(
            session.state,
            ServerState::Ready,
            "{:?}",
            session.last_failure
        );
        assert!(
            session
                .backend
                .spawn_log
                .iter()
                .any(|line| line.contains("--generate-key") && line.contains("auth-key.pem"))
        );
        for marker in [
            "PURGATORY_AUTH_SIGNING_KEY_FILE",
            "PURGATORY_LOBBY_BIND",
            "PURGATORY_CHANNEL_ID",
        ] {
            let (_, env, _) = session
                .backend
                .captured_env
                .iter()
                .find(|(_, env, _)| env.iter().any(|(k, _)| k == marker))
                .unwrap();
            assert!(
                env.iter()
                    .any(|(k, v)| k == "PURGATORY_AUTH_PUBLIC_KEYS" && v == "k1 auth-public")
            );
            assert_eq!(
                env.iter()
                    .any(|(k, v)| k == "PURGATORY_AUTH_SIGNING_KEY_FILE"
                        && v.ends_with("auth-key.pem")),
                marker == "PURGATORY_AUTH_SIGNING_KEY_FILE"
            );
        }
        assert!(
            session
                .backend
                .captured_env
                .iter()
                .any(|(_, env, _)| env.iter().any(|(k, _)| k == "PURGATORY_LOBBY_PUBLIC_KEYS"))
        );
        session.world.install_test_probes(up(), false);
        session.run_lifecycle(now + Duration::from_secs(1));
        assert_eq!(session.state, ServerState::Degraded);
        assert!(
            session
                .snapshot(now)
                .last_failure
                .unwrap()
                .contains("health probe lost")
        );
        session.world.install_test_probes(up(), true);
        session.run_lifecycle(now + Duration::from_secs(2));
        assert_eq!(session.state, ServerState::Ready);
        assert!(session.last_failure.is_none());
        for (step, key) in [WorldServiceKey::Lobby, WorldServiceKey::Auth]
            .into_iter()
            .enumerate()
        {
            let pid = |world: &WorldRuntime| {
                world
                    .views()
                    .into_iter()
                    .find(|s| s.key == key)
                    .unwrap()
                    .pid
                    .unwrap()
            };
            let old = pid(&session.world);
            session.backend.alive.remove(&old);
            let tick = now + Duration::from_millis(2100 + 200 * step as u64);
            session.run_lifecycle(tick);
            assert_eq!(session.state, ServerState::Verifying);
            assert_ne!(old, pid(&session.world));
            session.run_lifecycle(tick + Duration::from_millis(100));
            assert_eq!(session.state, ServerState::Ready);
        }
        let director = |world: &WorldRuntime| {
            world
                .views()
                .into_iter()
                .find(|s| s.key == WorldServiceKey::Director)
                .unwrap()
                .pid
                .unwrap()
        };
        let original = director(&session.world);
        session.backend.alive.remove(&original);
        session
            .world
            .install_test_probes(Err("waiting".into()), true);
        session.run_lifecycle(now + Duration::from_secs(3));
        assert_eq!(session.state, ServerState::Verifying);
        let replacement = director(&session.world);
        assert_ne!(original, replacement);
        session.world.install_test_probes(up(), true);
        session.run_lifecycle(now + Duration::from_secs(4));
        assert_eq!(session.state, ServerState::Ready);
        session.backend.alive.remove(&replacement);
        session.run_lifecycle(now + Duration::from_secs(5));
        assert_eq!(session.state, ServerState::Failed);
        assert!(
            session
                .snapshot(now)
                .last_failure
                .unwrap()
                .contains("Director")
        );
    }

    #[test]
    fn multi_channel_build_is_once_and_registration_is_not_population_zero() {
        let (mut session, now) = harness(
            "multi-ready",
            FakeProcessBackend::new(),
            FakeHealthSource::none(),
        );
        fs::write(session.paths.director_exe(), b"director").unwrap();
        session.backend.print_env_stdout =
            "PURGATORY_DIRECTOR_PUBLIC_KEYS=d1 test-public-entry\n".to_string();
        assert_eq!(
            session.command(
                HubCommand::SetWorldLaunch {
                    topology: WorldTopology::Multi,
                    channels: 2,
                    capacity: 200,
                },
                now,
            ),
            CommandOutcome::Accepted
        );
        session
            .world
            .install_test_probes(Err("director not ready".into()), false);
        assert_eq!(
            session.command(HubCommand::Start, now),
            CommandOutcome::Accepted
        );
        session.run_lifecycle(now);
        let cargo_builds = session
            .backend
            .spawn_log
            .iter()
            .filter(|line| line.contains("cargo"))
            .count();
        assert_eq!(cargo_builds, 1, "{:?}", session.backend.spawn_log);
        let build = session.backend.spawn_log[0].as_str();
        assert!(build.contains("-p purgatory-server"), "{build}");
        assert!(build.contains("-p purgatory-world-director"), "{build}");
        assert_eq!(
            spawned_server_processes(&session.backend.spawn_log),
            0,
            "channels wait until the director answers: {:?}",
            session.backend.spawn_log
        );
        assert_ne!(session.state, ServerState::Ready);

        session.world.install_test_probes(Ok(Vec::new()), false);
        session.run_lifecycle(now + Duration::from_millis(1));
        assert_eq!(
            spawned_server_processes(&session.backend.spawn_log),
            2,
            "{:?}",
            session.backend.spawn_log
        );
        assert_eq!(session.state, ServerState::Verifying);
        let snap = session.snapshot(now);
        assert!(
            snap.world_services
                .iter()
                .all(|svc| svc.population.is_none())
        );
        let token = session
            .world
            .secret_token()
            .expect("service token")
            .to_string();
        assert!(
            snap.log_lines.iter().all(|line| !line.contains(&token)),
            "service token reached the Hub log"
        );
        assert!(
            session
                .backend
                .captured_env
                .iter()
                .any(|(_, env, removed)| {
                    env.iter()
                        .any(|(key, value)| key == "PURGATORY_CHANNEL_ID" && value == "1")
                        && env
                            .iter()
                            .any(|(key, _)| key == "PURGATORY_DIRECTOR_SERVICE_TOKEN")
                        && removed.iter().any(|key| key == "PURGATORY_DEV_ADMIN_TOKEN")
                })
        );

        session.world.install_test_probes(
            Ok(vec![
                crate::world::ListedChannel {
                    id: 1,
                    players: 2,
                    capacity: 200,
                    status: "up".into(),
                },
                crate::world::ListedChannel {
                    id: 2,
                    players: 1,
                    capacity: 200,
                    status: "up".into(),
                },
            ]),
            true,
        );
        session.run_lifecycle(now + Duration::from_millis(2));
        assert_eq!(session.state, ServerState::Ready);
        let snap = session.snapshot(now);
        let channel_1 = snap
            .world_services
            .iter()
            .find(|svc| svc.key == WorldServiceKey::Channel(1))
            .unwrap();
        assert_eq!(channel_1.population, Some((2, 200)));
        assert_eq!(channel_1.endpoint, "5001");

        session.command(HubCommand::Stop, now);
        let log_dir = session.paths.dev_log_dir();
        for svc in session.world.views() {
            if let Some(pid) = svc.pid {
                let name = match svc.key {
                    WorldServiceKey::Director => "director",
                    WorldServiceKey::Lobby => "lobby",
                    WorldServiceKey::Channel(id) => match id {
                        1 => "channel-1",
                        2 => "channel-2",
                        _ => "channel",
                    },
                    WorldServiceKey::Auth => "auth",
                };
                if matches!(svc.key, WorldServiceKey::Channel(_)) {
                    fs::write(
                        log_dir.join(format!("{name}.log")),
                        format!(
                            "PURGATORY persistence shutdown drained pid={pid} save_failures=0\n"
                        ),
                    )
                    .unwrap();
                }
                if let Some(proc) = session.backend.alive.get_mut(&pid) {
                    proc.pending_exit = Some(0);
                }
            }
        }
        assert!(
            log_dir.join("channel-1.shutdown").is_file(),
            "stop writes the server shutdown file"
        );
        session.run_lifecycle(now + Duration::from_millis(3));
        assert!(
            session.backend.kill_log.is_empty(),
            "a clean shutdown must not force-kill: {:?}",
            session.backend.kill_log
        );
        assert_eq!(session.state, ServerState::Stopped);
    }

    #[test]
    fn multi_channel_launch_failure_stops_processes_that_never_became_ready() {
        let mut backend = FakeProcessBackend::new();
        backend.server_spawn_fail = true;
        let (mut session, now) = harness("multi-abort", backend, FakeHealthSource::none());
        fs::write(session.paths.director_exe(), b"director").unwrap();
        session.backend.print_env_stdout =
            "PURGATORY_DIRECTOR_PUBLIC_KEYS=d1 test-public-entry\n".to_string();
        session.world.install_test_probes(Ok(Vec::new()), false);
        session.command(
            HubCommand::SetWorldLaunch {
                topology: WorldTopology::Multi,
                channels: 2,
                capacity: 200,
            },
            now,
        );
        session.command(HubCommand::Start, now);
        session.run_lifecycle(now);
        assert!(
            session.backend.kill_log.is_empty(),
            "do not kill before the abort wait"
        );
        session.run_lifecycle(now + Duration::from_secs(4));
        assert!(
            !session.backend.kill_log.is_empty(),
            "a process that never became ready must not stay running"
        );
    }

    #[test]
    fn process_exists_is_not_ready() {
        let mut backend = FakeProcessBackend::new();
        backend.probe_exit = None;
        let (mut session, now) = harness("alive-not-ready", backend, FakeHealthSource::healthy());
        drive_to_ready(&mut session, now);
        assert!(session.server_alive());
        assert_ne!(session.state, ServerState::Ready);
        assert!(matches!(
            session.state,
            ServerState::Starting | ServerState::Verifying
        ));
    }

    #[test]
    fn ready_requires_probe_not_health() {
        let mut backend = FakeProcessBackend::new();
        backend.probe_exit = Some(0);
        let (mut session, now) = harness("ready-probe", backend, FakeHealthSource::none());
        drive_to_ready(&mut session, now);
        assert_eq!(session.state, ServerState::Ready);
        assert!(!session.metrics_ok);
        assert_eq!(
            session.tracked.as_ref().unwrap().origin,
            ProcessOrigin::Spawned
        );
    }

    #[test]
    fn ready_without_metrics_stays_ready() {
        let mut backend = FakeProcessBackend::new();
        backend.probe_exit = Some(0);
        let (mut session, now) = harness("ready-no-metrics", backend, FakeHealthSource::none());
        let now = drive_to_ready(&mut session, now);
        assert_eq!(session.state, ServerState::Ready);
        assert!(!session.metrics_ok);
        assert!(!session.metrics_seen_ok);
        // Several health polls while Ready must not falsely Degrade.
        for i in 1..=5 {
            session.run_lifecycle(now + LIFECYCLE_IDLE * i);
            assert_eq!(
                session.state,
                ServerState::Ready,
                "tick {i}: never-had-metrics must not Degrade"
            );
        }
    }

    #[test]
    fn new_server_session_does_not_inherit_metrics_seen_ok() {
        let mut backend = FakeProcessBackend::new();
        backend.probe_exit = Some(0);
        let (mut session, now) =
            harness("metrics-seen-reset", backend, FakeHealthSource::healthy());
        let now = drive_to_ready(&mut session, now);
        assert!(session.metrics_seen_ok);
        session.command(HubCommand::Stop, now);
        if let Some(pid) = session.tracked.as_ref().map(|t| t.pid) {
            session.backend.alive.remove(&pid);
        }
        session.run_lifecycle(now + LIFECYCLE_FAST);
        assert_eq!(session.state, ServerState::Stopped);
        assert!(!session.metrics_seen_ok);
        session.health.metrics = None;
        let now = drive_to_ready(&mut session, now + LIFECYCLE_IDLE);
        assert_eq!(session.state, ServerState::Ready);
        assert!(!session.metrics_seen_ok);
        session.run_lifecycle(now + LIFECYCLE_IDLE);
        assert_eq!(
            session.state,
            ServerState::Ready,
            "new PID without metrics must not Degrade from prior session"
        );
    }

    #[test]
    fn listener_unknown_does_not_block_ready() {
        let mut backend = FakeProcessBackend::new();
        backend.probe_exit = Some(0);
        let mut health = FakeHealthSource::healthy();
        health.listener = ListenerDiag::Unknown;
        let (mut session, now) = harness("listener", backend, health);
        drive_to_ready(&mut session, now);
        assert_eq!(session.state, ServerState::Ready);
        assert_eq!(session.listener, ListenerDiag::Unknown);
    }

    #[test]
    fn overlapping_start_is_ignored() {
        let mut backend = FakeProcessBackend::new();
        backend.hold_cargo = true;
        let (mut session, now) = harness("overlap", backend, FakeHealthSource::none());
        assert_eq!(
            session.command(HubCommand::Start, now),
            CommandOutcome::Accepted
        );
        assert_eq!(
            session.command(HubCommand::Start, now),
            CommandOutcome::Ignored
        );
        assert_eq!(session.backend.spawn_log.len(), 1);
    }

    #[test]
    fn start_server_build_does_not_filter_out_server_binary() {
        let mut backend = FakeProcessBackend::new();
        backend.hold_cargo = true;
        let (mut session, now) = harness("start-build-targets", backend, FakeHealthSource::none());

        assert_eq!(
            session.command(HubCommand::Start, now),
            CommandOutcome::Accepted
        );

        let build = session.backend.spawn_log.first().expect("cargo build");
        assert!(build.contains("-p purgatory-server"), "{build}");
        assert!(build.contains("-p purgatory-bot-client"), "{build}");
        assert!(
            !build.contains("--bin purgatory-load"),
            "mixed server+load build must not apply a global --bin filter: {build}"
        );
    }

    #[test]
    fn probe_prep_load_only_build_keeps_purgatory_load_bin_filter() {
        let paths = test_root("probe-build-target");
        let _ = fs::remove_file(paths.load_exe());
        let mut backend = FakeProcessBackend::new();
        backend.hold_cargo = true;
        let now = Instant::now();
        let mut session = HubSession::new(
            paths,
            backend,
            FakeHealthSource::none(),
            Some(PathBuf::from("cargo")),
            now,
        )
        .unwrap();

        session.command(HubCommand::Start, now);
        session.backend.hold_cargo = false;
        session.backend.cargo_exit = 0;
        if let Some(pid) = session.build.as_ref().map(|b| b.pid)
            && let Some(p) = session.backend.alive.get_mut(&pid)
        {
            p.pending_exit = Some(0);
        }
        session.run_lifecycle(now + LIFECYCLE_FAST);

        let probe_build = session
            .backend
            .spawn_log
            .iter()
            .find(|line| line.contains("--bin purgatory-load"))
            .expect("load-only probe build");
        assert!(
            probe_build.contains("-p purgatory-bot-client"),
            "{probe_build}"
        );
    }

    #[test]
    fn stop_supersedes_build() {
        let mut backend = FakeProcessBackend::new();
        backend.hold_cargo = true;
        let (mut session, now) = harness("supersede", backend, FakeHealthSource::none());
        session.command(HubCommand::Start, now);
        assert_eq!(session.state, ServerState::Building);
        session.command(HubCommand::Stop, now);
        assert!(!session.backend.kill_log.is_empty());
        assert!(session.job.is_stop() || session.state == ServerState::Stopping);
    }

    #[test]
    fn late_probe_after_cancel_is_ignored() {
        let mut backend = FakeProcessBackend::new();
        backend.probe_exit = None;
        let (mut session, now) = harness("late-probe", backend, FakeHealthSource::none());
        let now = drive_to_ready(&mut session, now);
        assert_eq!(session.state, ServerState::Verifying);
        session.probe_job_id = Some(JobId(999));
        if let Some(pid) = session.probe_pid
            && let Some(proc) = session.backend.alive.get_mut(&pid)
        {
            proc.pending_exit = Some(0);
        }
        session.run_lifecycle(now + LIFECYCLE_FAST);
        assert_ne!(session.state, ServerState::Ready);
    }

    #[test]
    fn adopted_origin_is_not_spawned() {
        let mut backend = FakeProcessBackend::new();
        backend.alive.insert(
            50,
            crate::backend::FakeProc {
                kind: crate::backend::FakeKind::Server,
                pending_exit: None,
                identity: None,
            },
        );
        backend.discovered = vec![DiscoveredProcess {
            pid: 50,
            exe_path: PathBuf::from("target/debug/purgatory-server.exe"),
            args: Vec::new(),
        }];
        let (session, _) = harness("adopt", backend, FakeHealthSource::none());
        let t = session.tracked.clone().expect("adopted");
        assert_eq!(t.pid, 50);
        assert_eq!(t.origin, ProcessOrigin::Adopted);
        assert_eq!(session.state, ServerState::Starting);
    }

    #[test]
    fn discovery_without_adopt_is_not_tracked() {
        let (mut session, _) = harness(
            "discover-only",
            FakeProcessBackend::new(),
            FakeHealthSource::none(),
        );
        session.backend.discovered = vec![DiscoveredProcess {
            pid: 77,
            exe_path: PathBuf::from("x"),
            args: Vec::new(),
        }];
        assert!(session.tracked.is_none());
        assert_eq!(session.state, ServerState::Stopped);
    }

    #[test]
    fn probe_prep_stays_starting() {
        let paths = test_root("probe-prep");
        let _ = fs::remove_file(paths.load_exe());
        let mut backend = FakeProcessBackend::new();
        backend.hold_cargo = true;
        let now = Instant::now();
        let mut session = HubSession::new(
            paths,
            backend,
            FakeHealthSource::none(),
            Some(PathBuf::from("cargo")),
            now,
        )
        .unwrap();
        session.command(HubCommand::Start, now);
        session.backend.hold_cargo = false;
        session.backend.cargo_exit = 0;
        if let Some(pid) = session.build.as_ref().map(|b| b.pid)
            && let Some(p) = session.backend.alive.get_mut(&pid)
        {
            p.pending_exit = Some(0);
        }
        session.run_lifecycle(now + LIFECYCLE_FAST);
        assert_eq!(session.state, ServerState::Starting);
        assert!(
            session
                .build
                .as_ref()
                .is_some_and(|b| b.reason == BuildReason::ProbePrep)
                || session
                    .backend
                    .spawn_log
                    .iter()
                    .any(|s| s.contains("purgatory-bot-client"))
        );
        assert_ne!(session.state, ServerState::Verifying);
    }

    #[test]
    fn readiness_timeout_fails_but_leaves_process() {
        let mut backend = FakeProcessBackend::new();
        backend.probe_exit = None;
        let (mut session, now) = harness("timeout", backend, FakeHealthSource::none());
        let now = drive_to_ready(&mut session, now);
        session.connection_reason =
            "purgatory-load --probe: server rejected: version_mismatch".into();
        session.run_lifecycle(now + READY_TIMEOUT + Duration::from_secs(1));
        assert_eq!(session.state, ServerState::Failed);
        assert!(session.tracked.is_some());
        assert!(session.server_alive());
        assert!(session.last_failure.as_deref().is_some_and(
            |reason| reason.contains("last probe:") && reason.contains("version_mismatch")
        ));
    }

    #[test]
    fn probe_protocol_skew_is_detected_from_probe_detail() {
        assert!(HubSession::<FakeProcessBackend, FakeHealthSource>::probe_detail_indicates_protocol_skew(
            "purgatory-load --probe: server rejected: version_mismatch"
        ));
        assert!(HubSession::<FakeProcessBackend, FakeHealthSource>::probe_detail_indicates_protocol_skew(
            "protocol mismatch"
        ));
        assert!(!HubSession::<FakeProcessBackend, FakeHealthSource>::probe_detail_indicates_protocol_skew(
            "QUIC connect timeout"
        ));
    }

    #[test]
    fn protocol_skew_restarts_and_rebuilds_server_and_probe_once() {
        let mut backend = FakeProcessBackend::new();
        backend.probe_exit = Some(1);
        let (mut session, now) = harness(
            "protocol-skew-rebuild",
            backend,
            FakeHealthSource::healthy(),
        );
        std::fs::write(
            session.paths.dev_log_dir().join("probe.log"),
            "purgatory-load --probe: server rejected: version mismatch\n",
        )
        .unwrap();

        drive_to_ready(&mut session, now);
        assert_eq!(session.state, ServerState::Building);
        assert!(!session.restart_after_stop);
        assert!(session.probe_prep_attempted);
        assert!(
            session
                .activity
                .view_lines()
                .iter()
                .any(|line| line.contains("rebuilding server + probe"))
        );

        let rebuild = session.backend.spawn_log.last().expect("restart build");
        assert!(rebuild.contains("-p purgatory-server"), "{rebuild}");
        assert!(rebuild.contains("-p purgatory-bot-client"), "{rebuild}");
        assert!(!rebuild.contains("--bin purgatory-load"), "{rebuild}");
    }

    #[test]
    fn degraded_after_ready_when_metrics_drop() {
        let mut backend = FakeProcessBackend::new();
        backend.probe_exit = Some(0);
        let (mut session, now) = harness("degraded", backend, FakeHealthSource::healthy());
        drive_to_ready(&mut session, now);
        assert_eq!(session.state, ServerState::Ready);
        session.health.metrics = None;
        session.run_lifecycle(now + LIFECYCLE_IDLE);
        assert_eq!(session.state, ServerState::Degraded);
    }

    #[test]
    fn activity_log_does_not_grow_without_bound() {
        let (mut session, _) = harness(
            "logcap",
            FakeProcessBackend::new(),
            FakeHealthSource::none(),
        );
        for i in 0..(ACTIVITY_LOG_CAP + 80) {
            session.log_hub(&format!("noise {i}"));
        }
        assert_eq!(session.activity.len(), ACTIVITY_LOG_CAP);
        assert_eq!(
            session.activity.view_lines().len(),
            crate::config::ACTIVITY_VIEW_LINES
        );
    }

    #[test]
    fn adopt_does_not_claim_ready() {
        let mut backend = FakeProcessBackend::new();
        backend.discovered = vec![DiscoveredProcess {
            pid: 50,
            exe_path: PathBuf::from("target/debug/purgatory-server.exe"),
            args: Vec::new(),
        }];
        let (mut session, now) = harness("adopt-not-ready", backend, FakeHealthSource::none());
        assert_eq!(session.state, ServerState::Starting);
        assert_eq!(
            session.tracked.as_ref().unwrap().origin,
            ProcessOrigin::Adopted
        );
        session.tick(now + LIFECYCLE_FAST);
        assert_ne!(session.state, ServerState::Ready);
        assert!(
            session
                .activity
                .view_lines()
                .iter()
                .any(|l| l.contains("verifying") || l.contains("Adopted"))
        );
    }

    #[test]
    fn empty_recovery_is_stopped_not_unexpected_exit() {
        let (mut session, now) = harness(
            "empty-recovery",
            FakeProcessBackend::new(),
            FakeHealthSource::none(),
        );
        session.tick(now + LIFECYCLE_IDLE);
        assert_eq!(session.state, ServerState::Stopped);
        assert!(session.tracked.is_none());
        assert!(session.last_failure.is_none() || session.state != ServerState::Failed);
        let logs = session.activity.view_lines().join("\n");
        assert!(
            !logs.contains("exited unexpectedly"),
            "unexpected-exit must not fire on a fresh session with no server"
        );
    }

    #[test]
    fn unexpected_exit_only_after_seen_alive() {
        let mut backend = FakeProcessBackend::new();
        backend.probe_exit = Some(0);
        let (mut session, now) = harness("seen-alive-exit", backend, FakeHealthSource::none());
        drive_to_ready(&mut session, now);
        assert_eq!(session.state, ServerState::Ready);
        let pid = session.tracked.as_ref().unwrap().pid;
        session.backend.alive.remove(&pid);
        session.run_lifecycle(now + LIFECYCLE_IDLE);
        assert_eq!(session.state, ServerState::Failed);
        assert!(
            session
                .last_failure
                .as_deref()
                .is_some_and(|s| s.contains("exited unexpectedly"))
        );
    }

    #[test]
    fn dev_admin_token_reaches_the_server_env_and_is_forgotten_on_exit() {
        let mut backend = FakeProcessBackend::new();
        backend.probe_exit = Some(0);
        let (mut session, now) = harness("dev-admin-token", backend, FakeHealthSource::none());
        drive_to_ready(&mut session, now);
        let server = captured(&session, "purgatory-server", false);
        let in_env: Vec<String> = server
            .1
            .iter()
            .filter(|(key, _)| key == purgatory_common::DEV_ADMIN_TOKEN_ENV)
            .map(|(_, value)| value.clone())
            .collect();
        assert_eq!(in_env.len(), 1, "exactly one token variable");
        let passed = in_env[0].as_str();
        assert!(passed.len() >= purgatory_common::DEV_ADMIN_MIN_TOKEN_BYTES);
        let held = session.snapshot(now).dev_admin_token.expect("token held");
        assert_eq!(held.as_str(), passed, "Hub holds the token it passed");
        assert!(
            !session.activity.view_lines().join("\n").contains(passed),
            "token must not reach the Hub log"
        );

        let pid = session.tracked.as_ref().unwrap().pid;
        session.backend.alive.remove(&pid);
        session.run_lifecycle(now + LIFECYCLE_IDLE);
        assert_eq!(session.state, ServerState::Failed);
        assert!(
            session.snapshot(now).dev_admin_token.is_none(),
            "an exited server's token must be forgotten"
        );
    }

    #[test]
    fn dev_admin_token_is_replaced_on_restart() {
        let mut backend = FakeProcessBackend::new();
        backend.probe_exit = Some(0);
        let (mut session, now) = harness("dev-admin-restart", backend, FakeHealthSource::none());
        let now = drive_to_ready(&mut session, now);
        let first = session
            .snapshot(now)
            .dev_admin_token
            .expect("first token")
            .as_str()
            .to_owned();
        session.command(HubCommand::Stop, now);
        let pid = session.tracked.as_ref().map(|t| t.pid);
        if let Some(pid) = pid {
            session.backend.alive.remove(&pid);
        }
        session.run_lifecycle(now + LIFECYCLE_IDLE);
        assert!(session.snapshot(now).dev_admin_token.is_none());
        let now = drive_to_ready(&mut session, now + LIFECYCLE_IDLE);
        let second = session
            .snapshot(now)
            .dev_admin_token
            .expect("second token")
            .as_str()
            .to_owned();
        assert_ne!(first, second);
    }

    #[test]
    fn drop_does_not_kill_detached_server() {
        let mut backend = FakeProcessBackend::new();
        backend.probe_exit = None;
        let (mut session, now) = harness("drop-detach", backend, FakeHealthSource::none());
        drive_to_ready(&mut session, now);
        let pid = session.tracked.as_ref().expect("spawned").pid;
        session.shutdown_session_jobs();
        assert!(
            !session.backend.kill_log.contains(&pid),
            "Hub shutdown must not kill the dedicated server"
        );
        assert!(
            session.backend.detach_log.contains(&pid),
            "Hub shutdown must detach the dedicated server wait-handle"
        );
    }

    #[test]
    fn vanished_adopt_is_stopped_not_unexpected_exit() {
        let mut backend = FakeProcessBackend::new();
        backend.discovered = vec![DiscoveredProcess {
            pid: 50,
            exe_path: PathBuf::from("target/debug/purgatory-server.exe"),
            args: Vec::new(),
        }];
        let (mut session, now) = harness("vanished-adopt", backend, FakeHealthSource::none());
        assert_eq!(session.state, ServerState::Starting);
        session.backend.discovered.clear();
        session.tick(now + LIFECYCLE_FAST);
        assert_eq!(session.state, ServerState::Stopped);
        assert!(session.tracked.is_none());
        let logs = session.activity.view_lines().join("\n");
        assert!(
            !logs.contains("exited unexpectedly"),
            "a scan hit that is gone before this session observed it live is not unexpected exit"
        );
    }

    #[test]
    fn adopted_pid_requires_matching_exe_path() {
        let mut backend = FakeProcessBackend::new();
        backend.discovered = vec![DiscoveredProcess {
            pid: 50,
            exe_path: PathBuf::from("target/debug/purgatory-server.exe"),
            args: Vec::new(),
        }];
        let (mut session, now) = harness("pid-reuse", backend, FakeHealthSource::none());
        session.tick(now + LIFECYCLE_FAST);
        assert!(session.seen_alive);
        assert_ne!(session.state, ServerState::Stopped);
        session.backend.discovered = vec![DiscoveredProcess {
            pid: 50,
            exe_path: PathBuf::from("C:/Windows/System32/notepad.exe"),
            args: Vec::new(),
        }];
        session.run_lifecycle(now + LIFECYCLE_IDLE);
        assert_eq!(session.state, ServerState::Failed);
        assert!(
            session
                .last_failure
                .as_deref()
                .is_some_and(|s| s.contains("exited unexpectedly"))
        );
    }

    #[test]
    fn adopt_then_verify_is_not_immediately_ready() {
        let mut backend = FakeProcessBackend::new();
        backend.probe_exit = None;
        backend.discovered = vec![DiscoveredProcess {
            pid: 50,
            exe_path: PathBuf::from("target/debug/purgatory-server.exe"),
            args: Vec::new(),
        }];
        let (mut session, now) = harness("adopt-verify", backend, FakeHealthSource::none());
        assert_eq!(session.state, ServerState::Starting);
        session.tick(now + LIFECYCLE_FAST);
        assert_eq!(session.state, ServerState::Verifying);
        assert_eq!(session.connection, CheckStatus::Unknown);
        assert_ne!(session.state, ServerState::Ready);
        if let Some(pid) = session.probe_pid
            && let Some(proc) = session.backend.alive.get_mut(&pid)
        {
            proc.pending_exit = Some(0);
        }
        session.run_lifecycle(now + LIFECYCLE_FAST + LIFECYCLE_FAST);
        assert_eq!(session.state, ServerState::Ready);
        assert_eq!(
            session.tracked.as_ref().unwrap().origin,
            ProcessOrigin::Adopted
        );
        assert_eq!(session.tracked.as_ref().unwrap().pid, 50);
    }

    #[test]
    fn reset_ignores_an_old_drained_line_after_an_unclean_exit() {
        let mut backend = FakeProcessBackend::new();
        backend.probe_exit = Some(0);
        let (mut session, now) = harness("reset-old-drain", backend, FakeHealthSource::none());
        let now = drive_to_ready(&mut session, now);
        let log = session.paths.dev_log_dir().join("server.log");
        std::fs::write(
            &log,
            "PURGATORY persistence shutdown drained pid=1 save_failures=0\n",
        )
        .unwrap();
        let pid = session.tracked.as_ref().expect("server").pid;
        assert_ne!(pid, 1);
        session.command(
            HubCommand::DatabaseReset {
                confirm: "Purgatory_dev".into(),
                admin_password: "admin-secret-value".into(),
            },
            now,
        );
        session.backend.alive.remove(&pid);
        session.tick(now + LIFECYCLE_FAST);
        assert_eq!(session.database_status, "error");
        assert!(
            session
                .database_detail
                .contains("did not shut down cleanly"),
            "{}",
            session.database_detail
        );
        assert!(
            session
                .backend
                .spawn_log
                .iter()
                .all(|line| !line.contains("--database-reset")),
            "{:?}",
            session.backend.spawn_log
        );
    }

    #[test]
    fn shutdown_verdict_requires_this_pid_and_zero_save_failures() {
        let old = "PURGATORY persistence shutdown drained pid=1 save_failures=0\n";
        assert_eq!(current_shutdown_verdict(old, 50), None);
        assert_eq!(
            current_shutdown_verdict(
                "PURGATORY persistence shutdown drained pid=50 save_failures=2\n",
                50
            ),
            Some(ShutdownVerdict::Failed)
        );
        assert_eq!(
            current_shutdown_verdict(
                "PURGATORY persistence shutdown timed out pid=50 save_failures=0\n",
                50
            ),
            Some(ShutdownVerdict::Failed)
        );
        let tail = format!("{old}PURGATORY persistence shutdown drained pid=50 save_failures=0\n");
        assert_eq!(
            current_shutdown_verdict(&tail, 50),
            Some(ShutdownVerdict::Clean)
        );
    }

    #[test]
    fn spawned_server_requests_clean_shutdown_without_a_file_database() {
        let mut backend = FakeProcessBackend::new();
        backend.probe_exit = Some(0);
        let (mut session, now) = harness("persist-isolate", backend, FakeHealthSource::none());
        drive_to_ready(&mut session, now);
        let shutdown = session
            .backend
            .extra_env_log
            .iter()
            .find(|(k, _)| k == "PURGATORY_SHUTDOWN_FILE")
            .map(|(_, v)| v.as_str());
        assert!(
            shutdown.is_some_and(|path| path.contains("server.shutdown")),
            "expected a shutdown file, got {shutdown:?}"
        );
        assert!(
            session
                .backend
                .extra_env_log
                .iter()
                .all(|(key, _)| key != "PURGATORY_DATA_DIR")
        );
    }

    #[test]
    fn spawned_server_uses_detached_lifetime() {
        let mut backend = FakeProcessBackend::new();
        backend.probe_exit = None;
        let (mut session, now) = harness("lifetime", backend, FakeHealthSource::none());
        drive_to_ready(&mut session, now);
        assert!(
            session
                .backend
                .lifetimes
                .contains(&ProcessLifetime::Detached)
        );
        assert!(
            session
                .backend
                .lifetimes
                .contains(&ProcessLifetime::Session)
        );
    }

    fn drive_ticks(
        session: &mut HubSession<FakeProcessBackend, FakeHealthSource>,
        mut now: Instant,
        n: u32,
    ) -> Instant {
        for _ in 0..n {
            now += LIFECYCLE_FAST;
            session.tick(now);
        }
        now
    }

    #[test]
    fn start_validation_ignored_unless_ready() {
        let (mut session, now) = harness(
            "rv-not-ready",
            FakeProcessBackend::new(),
            FakeHealthSource::none(),
        );
        assert_eq!(
            session.command(
                HubCommand::StartValidation {
                    spec: ValidationSpec::smoke(),
                },
                now
            ),
            CommandOutcome::Ignored
        );
        assert_eq!(session.validation_phase(), ValidationState::Idle);
    }

    #[test]
    fn runtime_validation_happy_path_passes() {
        let mut backend = FakeProcessBackend::new();
        backend.probe_exit = Some(0);
        backend.harness_exit = Some(0);
        let (mut session, now) = harness("rv-happy", backend, FakeHealthSource::healthy());
        let now = drive_to_ready(&mut session, now);
        assert_eq!(session.state, ServerState::Ready);
        assert_eq!(
            session.command(
                HubCommand::StartValidation {
                    spec: ValidationSpec::smoke(),
                },
                now
            ),
            CommandOutcome::Accepted
        );
        drive_ticks(&mut session, now, 8);
        assert_eq!(session.validation_phase(), ValidationState::Passed);
        assert_eq!(session.state, ServerState::Ready);
        assert!(
            session
                .backend
                .extra_env_log
                .iter()
                .any(|(k, v)| k == "PURGATORY_ADMISSION_CAP" && v == "256"),
            "RV restart must launch the server with load-mode ExtraEnv"
        );
        assert!(
            session
                .backend
                .spawn_log
                .iter()
                .any(|s| s.contains("--preset") && s.contains("smoke")),
            "harness argv must include the preset"
        );
        assert!(
            session
                .backend
                .spawn_log
                .iter()
                .any(|s| s.contains("print-server-env") || s.contains("--print-server-env")),
        );
    }

    #[test]
    fn duplicate_start_validation_is_ignored() {
        let mut backend = FakeProcessBackend::new();
        backend.probe_exit = Some(0);
        let (mut session, now) = harness("rv-dup", backend, FakeHealthSource::none());
        let now = drive_to_ready(&mut session, now);
        session.backend.hold_cargo = true;
        assert_eq!(
            session.command(
                HubCommand::StartValidation {
                    spec: ValidationSpec::smoke(),
                },
                now
            ),
            CommandOutcome::Accepted
        );
        assert_eq!(
            session.command(
                HubCommand::StartValidation {
                    spec: ValidationSpec::smoke(),
                },
                now
            ),
            CommandOutcome::Ignored
        );
    }

    #[test]
    fn discovered_load_refuses_start_validation() {
        let mut backend = FakeProcessBackend::new();
        backend.probe_exit = Some(0);
        let (mut session, now) = harness("rv-load-running", backend, FakeHealthSource::none());
        let now = drive_to_ready(&mut session, now);
        session.backend.discovered = vec![DiscoveredProcess {
            pid: 9,
            exe_path: PathBuf::from("target/debug/purgatory-load.exe"),
            args: Vec::new(),
        }];
        assert_eq!(
            session.command(
                HubCommand::StartValidation {
                    spec: ValidationSpec::smoke(),
                },
                now
            ),
            CommandOutcome::Ignored
        );
        assert_eq!(session.validation_phase(), ValidationState::Idle);
    }

    #[test]
    fn cancel_during_validate_prep_does_not_kill_server() {
        let mut backend = FakeProcessBackend::new();
        backend.probe_exit = Some(0);
        let (mut session, now) = harness("rv-cancel-build", backend, FakeHealthSource::none());
        let now = drive_to_ready(&mut session, now);
        session.backend.hold_cargo = true;
        session.command(
            HubCommand::StartValidation {
                spec: ValidationSpec::smoke(),
            },
            now,
        );
        let server_pid = session.tracked.as_ref().unwrap().pid;
        session.command(HubCommand::StopValidation, now);
        assert_eq!(session.validation_phase(), ValidationState::Cancelled);
        assert_eq!(session.state, ServerState::Ready);
        assert!(
            !session.backend.kill_log.contains(&server_pid),
            "cancel must not kill the detached server"
        );
    }

    #[test]
    fn cancel_during_harness_kills_harness_not_server() {
        let mut backend = FakeProcessBackend::new();
        backend.probe_exit = Some(0);
        backend.harness_exit = None;
        let (mut session, now) = harness("rv-cancel-harness", backend, FakeHealthSource::healthy());
        let now = drive_to_ready(&mut session, now);
        session.command(
            HubCommand::StartValidation {
                spec: ValidationSpec::smoke(),
            },
            now,
        );
        drive_ticks(&mut session, now, 8);
        assert_eq!(session.validation_phase(), ValidationState::Running);
        let server_pid = session.tracked.as_ref().unwrap().pid;
        let harness_pid = session.validation.as_ref().unwrap().harness_pid.unwrap();
        session.command(HubCommand::StopValidation, Instant::now());
        assert_eq!(session.validation_phase(), ValidationState::Cancelled);
        assert!(session.backend.kill_log.contains(&harness_pid));
        assert!(
            !session.backend.kill_log.contains(&server_pid),
            "cancel must not kill the current detached server"
        );
        assert!(session.server_alive());
    }

    #[test]
    fn server_stop_clears_runtime_validation() {
        let mut backend = FakeProcessBackend::new();
        backend.probe_exit = Some(0);
        let (mut session, now) = harness("rv-stop-clears", backend, FakeHealthSource::none());
        let now = drive_to_ready(&mut session, now);
        session.backend.hold_cargo = true;
        session.command(
            HubCommand::StartValidation {
                spec: ValidationSpec::smoke(),
            },
            now,
        );
        session.command(HubCommand::Stop, now);
        assert!(!session.validation_is_active());
        assert_eq!(session.validation_phase(), ValidationState::Cancelled);
    }

    #[test]
    fn drop_kills_harness_not_detached_server() {
        let mut backend = FakeProcessBackend::new();
        backend.probe_exit = Some(0);
        backend.harness_exit = None;
        let (mut session, now) = harness("rv-drop", backend, FakeHealthSource::healthy());
        let now = drive_to_ready(&mut session, now);
        session.command(
            HubCommand::StartValidation {
                spec: ValidationSpec::smoke(),
            },
            now,
        );
        drive_ticks(&mut session, now, 8);
        let server_pid = session.tracked.as_ref().unwrap().pid;
        let harness_pid = session.validation.as_ref().unwrap().harness_pid.unwrap();
        session.shutdown_session_jobs();
        assert!(session.backend.kill_log.contains(&harness_pid));
        assert!(
            !session.backend.kill_log.contains(&server_pid),
            "Hub drop must not kill the dedicated server"
        );
        assert!(session.backend.detach_log.contains(&server_pid));
    }

    #[test]
    fn stale_print_server_env_is_orchestration_failed() {
        let mut backend = FakeProcessBackend::new();
        backend.probe_exit = Some(0);
        backend.print_env_exit = 2;
        backend.print_env_stderr = "error: unexpected argument '--preset' found".to_string();
        let (mut session, now) = harness("rv-stale", backend, FakeHealthSource::healthy());
        let now = drive_to_ready(&mut session, now);
        session.command(
            HubCommand::StartValidation {
                spec: ValidationSpec::smoke(),
            },
            now,
        );
        drive_ticks(&mut session, now, 4);
        assert_eq!(
            session.validation_phase(),
            ValidationState::OrchestrationFailed
        );
        assert_eq!(session.state, ServerState::Ready);
    }

    #[test]
    fn second_hub_session_on_same_workspace_fails() {
        let paths = test_root("rv-lock");
        let now = Instant::now();
        let first = HubSession::new(
            paths.clone(),
            FakeProcessBackend::new(),
            FakeHealthSource::none(),
            Some(PathBuf::from("cargo")),
            now,
        )
        .expect("first session");
        let second = HubSession::new(
            paths,
            FakeProcessBackend::new(),
            FakeHealthSource::none(),
            Some(PathBuf::from("cargo")),
            now,
        );
        assert!(second.is_err(), "second Hub must be refused");
        drop(first);
    }

    #[test]
    fn live_status_malformed_is_not_failure() {
        let mut backend = FakeProcessBackend::new();
        backend.probe_exit = Some(0);
        backend.harness_exit = None;
        let (mut session, now) = harness("rv-live", backend, FakeHealthSource::healthy());
        let now = drive_to_ready(&mut session, now);
        session.command(
            HubCommand::StartValidation {
                spec: ValidationSpec::smoke(),
            },
            now,
        );
        drive_ticks(&mut session, now, 8);
        assert_eq!(session.validation_phase(), ValidationState::Running);
        let load_root = session.paths.root.join("logs").join("load");
        fs::create_dir_all(load_root.join("run_x")).unwrap();
        fs::write(load_root.join("current_run.txt"), "run_x\n").unwrap();
        fs::write(
            load_root.join("run_x").join("live_status.json"),
            "{not json",
        )
        .unwrap();
        let snap = session.snapshot(now);
        assert!(!snap.validation_live.available);
        assert_eq!(snap.validation, ValidationState::Running);
    }

    #[test]
    fn server_log_tail_reads_file() {
        let (mut session, now) = harness(
            "server-log",
            FakeProcessBackend::new(),
            FakeHealthSource::none(),
        );
        let path = session.paths.dev_log_dir().join("server.log");
        fs::write(&path, "handshake accepted connection_id=7\n").unwrap();
        session.tick(now + LIFECYCLE_IDLE);
        let snap = session.snapshot(now);
        assert!(
            snap.server_log_lines
                .iter()
                .any(|l| l.contains("handshake accepted") && l.contains("server |")),
            "server page must show tailed server.log lines"
        );
        assert!(
            snap.server_log_lines.iter().any(|l| {
                l.as_bytes().get(2) == Some(&b':') && l.as_bytes().get(5) == Some(&b':')
            }),
            "tailed lines must include HH:MM:SS"
        );
    }

    #[test]
    fn missing_server_log_is_empty_not_failure() {
        let (mut session, now) = harness(
            "server-log-missing",
            FakeProcessBackend::new(),
            FakeHealthSource::none(),
        );
        let _ = fs::remove_file(session.paths.dev_log_dir().join("server.log"));
        session.tick(now + LIFECYCLE_IDLE);
        let snap = session.snapshot(now);
        assert!(snap.server_log_lines.is_empty());
        assert_eq!(snap.server_state, ServerState::Stopped);
    }

    #[test]
    fn multi_channel_server_log_shows_tagged_service_lines() {
        let (mut session, now) = harness(
            "server-log-multi",
            FakeProcessBackend::new(),
            FakeHealthSource::none(),
        );
        assert_eq!(
            session.command(
                HubCommand::SetWorldLaunch {
                    topology: WorldTopology::Multi,
                    channels: 2,
                    capacity: 200,
                },
                now
            ),
            CommandOutcome::Accepted
        );
        let dir = session.paths.dev_log_dir();
        fs::write(dir.join("director.log"), "director boot\n").unwrap();
        fs::write(dir.join("channel-1.log"), "channel one\n").unwrap();
        fs::write(dir.join("channel-2.log"), "channel two\n").unwrap();
        session.tick(now + LIFECYCLE_IDLE);
        let snap = session.snapshot(now);
        assert_eq!(snap.server_log_selected, ServerLogSource::All);
        assert!(
            snap.server_log_sources
                .iter()
                .any(|(source, _)| *source == ServerLogSource::Director)
        );
        assert!(
            snap.server_log_sources
                .iter()
                .any(|(source, _)| *source == ServerLogSource::Channel(1))
        );
        assert!(
            snap.server_log_lines
                .iter()
                .any(|l| l.contains("[Director]") && l.contains("director boot")),
            "got {:?}",
            snap.server_log_lines
        );
        assert!(
            snap.server_log_lines
                .iter()
                .any(|l| l.contains("[CH 1]") && l.contains("channel one"))
        );
        assert!(
            snap.server_log_lines
                .iter()
                .any(|l| l.contains("[CH 2]") && l.contains("channel two"))
        );
        assert_eq!(
            session.command(
                HubCommand::SetServerLogSource {
                    source: ServerLogSource::Channel(2)
                },
                now
            ),
            CommandOutcome::Accepted
        );
        let snap = session.snapshot(now);
        assert!(snap.server_log_lines.iter().all(|l| l.contains("[CH 2]")));
        assert_eq!(
            session.command(HubCommand::ClearServerLog, now),
            CommandOutcome::Accepted
        );
        let snap = session.snapshot(now);
        assert!(snap.server_log_lines.is_empty());
    }

    #[test]
    fn load_compatible_ready_spawns_harness() {
        let mut backend = FakeProcessBackend::new();
        backend.probe_exit = Some(0);
        backend.harness_exit = Some(0);
        let (mut session, now) = harness("load-compat", backend, FakeHealthSource::healthy());
        let now = drive_to_ready(&mut session, now);
        assert_eq!(
            session.command(
                HubCommand::StartLoad {
                    spec: LoadSpec {
                        count: 2,
                        duration: crate::load::LoadDuration::OneMinute,
                        ..LoadSpec::default()
                    },
                },
                now
            ),
            CommandOutcome::Accepted
        );
        drive_ticks(&mut session, now, 4);
        assert_eq!(session.load_phase(), LoadState::Passed);
        assert!(
            session
                .backend
                .spawn_log
                .iter()
                .any(|s| s.contains("--count") && s.contains("2"))
        );
    }

    #[test]
    fn load_incompatible_restarts_with_extra_env() {
        let mut backend = FakeProcessBackend::new();
        backend.probe_exit = Some(0);
        backend.harness_exit = Some(0);
        let (mut session, now) = harness(
            "load-restart",
            backend,
            FakeHealthSource::load_incompatible(),
        );
        let now = drive_to_ready(&mut session, now);
        // After Ready, make metrics incompatible for the StartLoad gate.
        session.health = FakeHealthSource::load_incompatible();
        assert_eq!(
            session.command(
                HubCommand::StartLoad {
                    spec: LoadSpec {
                        count: 10,
                        ..LoadSpec::default()
                    },
                },
                now
            ),
            CommandOutcome::Accepted
        );
        drive_ticks(&mut session, now, 10);
        assert_eq!(session.load_phase(), LoadState::Passed);
        assert!(
            session
                .backend
                .extra_env_log
                .iter()
                .any(|(k, v)| k == "PURGATORY_ADMISSION_CAP" && v == "256")
        );
    }

    #[test]
    fn load_refused_while_validation_active() {
        let mut backend = FakeProcessBackend::new();
        backend.probe_exit = Some(0);
        let (mut session, now) = harness("load-vs-rv", backend, FakeHealthSource::healthy());
        let now = drive_to_ready(&mut session, now);
        session.backend.hold_cargo = true;
        assert_eq!(
            session.command(
                HubCommand::StartValidation {
                    spec: ValidationSpec::smoke(),
                },
                now
            ),
            CommandOutcome::Accepted
        );
        assert!(session.validation_is_active());
        assert_eq!(
            session.command(
                HubCommand::StartLoad {
                    spec: LoadSpec::default(),
                },
                now
            ),
            CommandOutcome::Ignored
        );
    }

    #[test]
    fn stop_load_does_not_kill_server() {
        let mut backend = FakeProcessBackend::new();
        backend.probe_exit = Some(0);
        backend.harness_exit = None;
        let (mut session, now) = harness("load-stop", backend, FakeHealthSource::healthy());
        let now = drive_to_ready(&mut session, now);
        session.command(
            HubCommand::StartLoad {
                spec: LoadSpec {
                    count: 2,
                    ..LoadSpec::default()
                },
            },
            now,
        );
        drive_ticks(&mut session, now, 2);
        let server_pid = session.tracked.as_ref().unwrap().pid;
        let harness_pid = session.load.as_ref().unwrap().harness_pid.unwrap();
        session.command(HubCommand::StopLoad, Instant::now());
        assert_eq!(session.load_phase(), LoadState::Cancelled);
        assert!(session.backend.kill_log.contains(&harness_pid));
        assert!(!session.backend.kill_log.contains(&server_pid));
    }

    #[test]
    fn clients_queue_until_ready_then_launch() {
        let mut backend = FakeProcessBackend::new();
        backend.probe_exit = Some(0);
        let (mut session, now) = harness("clients-queue", backend, FakeHealthSource::healthy());
        assert_eq!(
            session.command(HubCommand::RequestClients { count: 1 }, now),
            CommandOutcome::Accepted
        );
        assert_eq!(session.pending_clients, 1);
        assert!(session.clients.is_empty());
        let now = drive_to_ready(&mut session, now);
        drive_ticks(&mut session, now, 4);
        assert_eq!(session.pending_clients, 0);
        assert_eq!(session.clients.len(), 1);
        assert!(
            session
                .backend
                .lifetimes
                .contains(&ProcessLifetime::Detached)
        );
        let build_pos = session
            .backend
            .spawn_log
            .iter()
            .position(|line| line.contains("build") && line.contains("purgatory-client"))
            .expect("queued client builds before launch");
        let launch_pos = session
            .backend
            .spawn_log
            .iter()
            .rposition(|line| line.contains("purgatory-client") && !line.contains("build"))
            .expect("client exe launch");
        assert!(
            build_pos < launch_pos,
            "stale client exe must not launch before its build: {:?}",
            session.backend.spawn_log
        );
    }

    #[test]
    fn open_client_build_does_not_launch_until_cargo_exits() {
        let mut backend = FakeProcessBackend::new();
        backend.probe_exit = Some(0);
        let (mut session, now) = harness("client-build-wait", backend, FakeHealthSource::healthy());
        let now = drive_to_ready(&mut session, now);
        assert_eq!(session.state, ServerState::Ready);
        session.backend.hold_cargo = true;
        assert_eq!(
            session.command(HubCommand::RequestClients { count: 1 }, now),
            CommandOutcome::Accepted
        );
        assert!(session.build.is_some());
        assert_eq!(
            session.build.as_ref().unwrap().reason,
            BuildReason::OpenClient
        );
        drive_ticks(&mut session, now, 6);
        assert!(
            session.clients.is_empty(),
            "must not launch while open-client cargo holds the exe"
        );
        assert_eq!(session.pending_clients, 1);
        let cargo_pid = session.build.as_ref().unwrap().pid;
        if let Some(proc) = session.backend.alive.get_mut(&cargo_pid) {
            proc.pending_exit = Some(0);
        }
        drive_ticks(&mut session, now + Duration::from_millis(500), 6);
        assert_eq!(session.pending_clients, 0);
        assert_eq!(session.clients.len(), 1);
    }

    #[test]
    fn drop_does_not_kill_detached_clients() {
        let mut backend = FakeProcessBackend::new();
        backend.probe_exit = Some(0);
        let (mut session, now) = harness("client-drop", backend, FakeHealthSource::healthy());
        let now = drive_to_ready(&mut session, now);
        session.command(HubCommand::RequestClients { count: 1 }, now);
        drive_ticks(&mut session, now, 4);
        let client_pid = session.clients[0].pid;
        session.shutdown_session_jobs();
        assert!(!session.backend.kill_log.contains(&client_pid));
        assert!(session.backend.detach_log.contains(&client_pid));
    }

    #[test]
    fn rebuild_skips_running_server() {
        let mut backend = FakeProcessBackend::new();
        backend.probe_exit = Some(0);
        let (mut session, now) = harness("rebuild-skip", backend, FakeHealthSource::healthy());
        let now = drive_to_ready(&mut session, now);
        session.backend.discovered = vec![DiscoveredProcess {
            pid: session.tracked.as_ref().unwrap().pid,
            exe_path: session.paths.server_exe(),
            args: Vec::new(),
        }];
        session.backend.hold_cargo = true;
        assert_eq!(
            session.command(HubCommand::Rebuild, now),
            CommandOutcome::Accepted
        );
        assert!(
            session
                .backend
                .spawn_log
                .iter()
                .any(|s| s.contains("purgatory-client"))
        );
        assert!(
            !session
                .backend
                .spawn_log
                .last()
                .unwrap()
                .contains("purgatory-server")
        );
        assert!(
            session
                .backend
                .spawn_log
                .iter()
                .any(|s| s.contains("purgatory-animation-lab"))
        );
    }

    #[test]
    fn rebuild_includes_animation_lab() {
        let (mut session, now) = harness(
            "rebuild-lab",
            FakeProcessBackend::new(),
            FakeHealthSource::none(),
        );
        assert_eq!(
            session.command(HubCommand::Rebuild, now),
            CommandOutcome::Accepted
        );
        let cargo = session
            .backend
            .spawn_log
            .iter()
            .find(|s| s.contains("purgatory-animation-lab"))
            .cloned()
            .expect("rebuild cargo should include Animation Lab");
        assert!(cargo.contains("purgatory-server"));
        assert!(cargo.contains("purgatory-client"));
    }

    #[test]
    fn rebuild_skips_running_animation_lab() {
        let (mut session, now) = harness(
            "rebuild-lab-skip",
            FakeProcessBackend::new(),
            FakeHealthSource::none(),
        );
        let lab_exe = session.paths.animation_lab_exe();
        if let Some(parent) = lab_exe.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(&lab_exe, b"").unwrap();
        session.backend.discovered = vec![DiscoveredProcess {
            pid: 8801,
            exe_path: lab_exe,
            args: Vec::new(),
        }];
        assert_eq!(
            session.command(HubCommand::Rebuild, now),
            CommandOutcome::Accepted
        );
        let cargo = session
            .backend
            .spawn_log
            .iter()
            .find(|s| s.contains("purgatory-client"))
            .cloned()
            .expect("rebuild should still build client");
        assert!(
            !cargo.contains("purgatory-animation-lab"),
            "running Animation Lab must be skipped: {cargo}"
        );
    }

    #[test]
    fn kill_all_stops_server_and_clients() {
        let mut backend = FakeProcessBackend::new();
        backend.probe_exit = Some(0);
        let (mut session, now) = harness("kill-all", backend, FakeHealthSource::healthy());
        let now = drive_to_ready(&mut session, now);
        session.command(HubCommand::RequestClients { count: 1 }, now);
        drive_ticks(&mut session, now, 4);
        let server_pid = session.tracked.as_ref().unwrap().pid;
        let client_pid = session.clients[0].pid;
        session.command(HubCommand::KillAll, Instant::now());
        assert_eq!(session.state, ServerState::Stopped);
        assert!(session.backend.kill_log.contains(&server_pid));
        assert!(session.backend.kill_log.contains(&client_pid));
    }

    #[test]
    fn kill_all_stops_a_workspace_lobby() {
        let (mut session, now) = harness(
            "kill-lobby",
            FakeProcessBackend::new(),
            FakeHealthSource::none(),
        );
        session.backend.discovered.push(DiscoveredProcess {
            pid: 7770,
            exe_path: session
                .paths
                .target_prefix()
                .join("debug")
                .join(exe_name(LOBBY_STEM)),
            args: Vec::new(),
        });
        session.command(HubCommand::KillAll, now);
        assert!(
            session.backend.kill_log.contains(&7770),
            "Kill All must stop purgatory-lobby: {:?}",
            session.backend.kill_log
        );
    }

    #[test]
    fn quality_gate_spawns_visible() {
        let (mut session, now) = harness("qg", FakeProcessBackend::new(), FakeHealthSource::none());
        // Create the platform's fake gate script (check.ps1 / check.sh).
        let gate = session.paths.check_script();
        fs::create_dir_all(gate.parent().unwrap()).unwrap();
        fs::write(&gate, "echo ok\n").unwrap();
        assert_eq!(
            session.command(HubCommand::QualityGate, now),
            CommandOutcome::Accepted
        );
        assert!(
            session
                .backend
                .spawn_log
                .iter()
                .any(|s| s.contains("visible") && s.contains("check."))
        );
    }

    #[test]
    fn launch_animation_lab_does_not_require_ready() {
        let (mut session, now) = harness(
            "anim-lab",
            FakeProcessBackend::new(),
            FakeHealthSource::none(),
        );
        fs::write(
            session
                .paths
                .root
                .join("target")
                .join("debug")
                .join(exe_name("purgatory-animation-lab")),
            b"",
        )
        .unwrap();
        assert_eq!(session.state, ServerState::Stopped);
        assert_eq!(
            session.command(HubCommand::LaunchAnimationLab, now),
            CommandOutcome::Accepted
        );
        assert!(
            session
                .backend
                .spawn_log
                .iter()
                .any(|s| s.contains("visible") && s.contains("purgatory-animation-lab"))
        );
    }

    #[test]
    fn kill_all_does_not_stop_animation_lab() {
        let (mut session, now) = harness(
            "anim-lab-kill",
            FakeProcessBackend::new(),
            FakeHealthSource::none(),
        );
        fs::write(
            session
                .paths
                .root
                .join("target")
                .join("debug")
                .join(exe_name("purgatory-animation-lab")),
            b"",
        )
        .unwrap();
        assert_eq!(
            session.command(HubCommand::LaunchAnimationLab, now),
            CommandOutcome::Accepted
        );
        let lab_pids: Vec<u32> = session
            .backend
            .alive
            .iter()
            .filter(|(_, proc)| proc.kind == crate::backend::FakeKind::Other)
            .map(|(pid, _)| *pid)
            .collect();
        assert!(!lab_pids.is_empty());
        session.command(HubCommand::KillAll, Instant::now());
        for pid in lab_pids {
            assert!(
                !session.backend.kill_log.contains(&pid),
                "Kill All must not terminate Animation Lab pid {pid}"
            );
        }
    }

    fn write_phase78_gate_script(session: &HubSession<FakeProcessBackend, FakeHealthSource>) {
        let scripts = session.paths.root.join("scripts");
        fs::create_dir_all(&scripts).unwrap();
        fs::write(scripts.join("phase_78_gate.ps1"), "echo gate\n").unwrap();
    }

    #[test]
    fn phase78_gate_suppresses_adoption_and_probe_until_exit() {
        let mut backend = FakeProcessBackend::new();
        backend.probe_exit = Some(0);
        let (mut session, now) = harness("p78-iso", backend, FakeHealthSource::healthy());
        write_phase78_gate_script(&session);
        assert_eq!(
            session.command(HubCommand::Phase78Gate, now),
            CommandOutcome::Accepted
        );
        assert!(session.phase78_gate_pid.is_some());
        let gate_pid = session.phase78_gate_pid.unwrap();

        // Ladder-owned release server appears while Hub is Stopped.
        session.backend.discovered = vec![DiscoveredProcess {
            pid: 4242,
            exe_path: PathBuf::from("target/release/purgatory-server.exe"),
            args: Vec::new(),
        }];
        session.backend.alive.insert(
            4242,
            crate::backend::FakeProc {
                kind: crate::backend::FakeKind::Server,
                pending_exit: None,
                identity: None,
            },
        );
        let now = now + RECOVERY_INTERVAL + Duration::from_millis(1);
        session.run_lifecycle(now);
        assert!(
            session.tracked.is_none(),
            "must not adopt ladder server during gate"
        );
        assert_eq!(session.state, ServerState::Stopped);
        assert!(
            !session
                .backend
                .spawn_log
                .iter()
                .any(|s| s.contains("--probe")),
            "must not readiness-probe ladder server during gate"
        );

        // Gate exits → discovery restored.
        session.backend.alive.remove(&gate_pid);
        let now = now + RECOVERY_INTERVAL + Duration::from_millis(1);
        session.run_lifecycle(now);
        assert!(session.phase78_gate_pid.is_none());
        assert!(session.tracked.is_some());
        assert_eq!(session.tracked.as_ref().unwrap().pid, 4242);
        assert_eq!(session.state, ServerState::Starting);
    }

    #[test]
    fn phase78_gate_releases_adopted_server_without_killing() {
        let mut backend = FakeProcessBackend::new();
        backend.probe_exit = None;
        backend.alive.insert(
            50,
            crate::backend::FakeProc {
                kind: crate::backend::FakeKind::Server,
                pending_exit: None,
                identity: None,
            },
        );
        backend.discovered = vec![DiscoveredProcess {
            pid: 50,
            exe_path: PathBuf::from("target/release/purgatory-server.exe"),
            args: Vec::new(),
        }];
        let (mut session, now) = harness("p78-release", backend, FakeHealthSource::none());
        write_phase78_gate_script(&session);
        assert_eq!(session.state, ServerState::Starting);
        session.run_lifecycle(now + LIFECYCLE_FAST);
        assert_eq!(session.state, ServerState::Verifying);
        assert!(session.probe_pid.is_some());

        assert_eq!(
            session.command(HubCommand::Phase78Gate, now),
            CommandOutcome::Accepted
        );
        assert!(session.tracked.is_none());
        assert_eq!(session.state, ServerState::Stopped);
        assert!(session.probe_pid.is_none());
        assert!(
            !session.backend.kill_log.contains(&50),
            "must not kill ladder-owned adopted server"
        );
        assert!(session.backend.detach_log.contains(&50));
    }

    #[test]
    fn phase78_gate_stop_does_not_kill_discovered_ladder_servers() {
        let (mut session, now) = harness(
            "p78-stop",
            FakeProcessBackend::new(),
            FakeHealthSource::none(),
        );
        write_phase78_gate_script(&session);
        assert_eq!(
            session.command(HubCommand::Phase78Gate, now),
            CommandOutcome::Accepted
        );
        session.backend.discovered = vec![DiscoveredProcess {
            pid: 99,
            exe_path: PathBuf::from("target/release/purgatory-server.exe"),
            args: Vec::new(),
        }];
        session.command(HubCommand::Stop, now);
        assert!(!session.backend.kill_log.contains(&99));
        assert_eq!(session.state, ServerState::Stopped);
    }

    #[test]
    fn normal_hub_ready_still_probes_when_gate_inactive() {
        let mut backend = FakeProcessBackend::new();
        backend.probe_exit = Some(0);
        let (mut session, now) = harness("p78-normal-probe", backend, FakeHealthSource::healthy());
        assert!(session.phase78_gate_pid.is_none());
        let now = drive_to_ready(&mut session, now);
        assert_eq!(session.state, ServerState::Ready);
        assert!(
            session
                .backend
                .spawn_log
                .iter()
                .any(|s| s.contains("--probe"))
        );
        let _ = now;
    }

    #[test]
    fn start_server_builds_load_with_server() {
        let mut backend = FakeProcessBackend::new();
        backend.hold_cargo = true;
        let (mut session, now) = harness("start-builds-load", backend, FakeHealthSource::none());
        session.command(HubCommand::Start, now);
        assert!(
            session
                .backend
                .spawn_log
                .iter()
                .any(|s| { s.contains("purgatory-server") && s.contains("purgatory-bot-client") }),
            "spawn_log={:?}",
            session.backend.spawn_log
        );
    }

    #[test]
    fn probe_uses_load_beside_adopted_release_server() {
        let paths = test_root("probe-sibling");
        let release = paths.root.join("target").join("release");
        fs::create_dir_all(&release).unwrap();
        let server_exe = release.join(exe_name("purgatory-server"));
        let load_exe = release.join(exe_name("purgatory-load"));
        fs::write(&server_exe, b"server").unwrap();
        fs::write(&load_exe, b"load").unwrap();

        let mut backend = FakeProcessBackend::new();
        backend.probe_exit = Some(0);
        backend.alive.insert(
            88,
            crate::backend::FakeProc {
                kind: crate::backend::FakeKind::Server,
                pending_exit: None,
                identity: None,
            },
        );
        backend.discovered = vec![DiscoveredProcess {
            pid: 88,
            exe_path: server_exe.clone(),
            args: Vec::new(),
        }];
        let now = Instant::now();
        let mut session = HubSession::new(
            paths,
            backend,
            FakeHealthSource::healthy(),
            Some(PathBuf::from("cargo")),
            now,
        )
        .unwrap();
        assert_eq!(session.state, ServerState::Starting);
        session.run_lifecycle(now + LIFECYCLE_FAST);
        assert_eq!(session.state, ServerState::Verifying);
        let snap = session.snapshot(now + LIFECYCLE_FAST);
        let _ = snap;
        assert!(
            session
                .activity
                .view_lines()
                .iter()
                .any(|l| l.contains("release") && l.contains("purgatory-load")),
            "activity should log release probe EXE; lines={:?}",
            session.activity.view_lines()
        );
    }

    #[test]
    fn stale_probe_binary_triggers_probe_prep_rebuild() {
        let paths = test_root("stale-probe");
        let server = paths.server_exe();
        let load = paths.load_exe();
        // Make load older than server.
        let old = std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(100);
        let new = std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(200);
        let _ = filetime_set(&load, old);
        let _ = filetime_set(&server, new);

        let mut backend = FakeProcessBackend::new();
        backend.hold_cargo = true;
        backend.alive.insert(
            70,
            crate::backend::FakeProc {
                kind: crate::backend::FakeKind::Server,
                pending_exit: None,
                identity: None,
            },
        );
        backend.discovered = vec![DiscoveredProcess {
            pid: 70,
            exe_path: server.clone(),
            args: Vec::new(),
        }];
        let now = Instant::now();
        let mut session = HubSession::new(
            paths,
            backend,
            FakeHealthSource::none(),
            Some(PathBuf::from("cargo")),
            now,
        )
        .unwrap();
        session.run_lifecycle(now + LIFECYCLE_FAST);
        assert_eq!(session.state, ServerState::Starting);
        assert!(
            session
                .build
                .as_ref()
                .is_some_and(|b| b.reason == BuildReason::ProbePrep),
            "expected ProbePrep for stale load"
        );
    }

    #[test]
    fn joint_server_load_build_skips_mtime_only_probe_rebuild() {
        let paths = test_root("joint-probe-fresh");
        let server = paths.server_exe();
        let load = paths.load_exe();
        let old = std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(100);
        let new = std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(200);
        let _ = filetime_set(&load, old);
        let _ = filetime_set(&server, new);

        let mut backend = FakeProcessBackend::new();
        backend.hold_cargo = true;
        let now = Instant::now();
        let mut session = HubSession::new(
            paths,
            backend,
            FakeHealthSource::none(),
            Some(PathBuf::from("cargo")),
            now,
        )
        .unwrap();
        session.command(HubCommand::Start, now);
        session.backend.hold_cargo = false;
        session.backend.cargo_exit = 0;
        if let Some(pid) = session.build.as_ref().map(|b| b.pid)
            && let Some(p) = session.backend.alive.get_mut(&pid)
        {
            p.pending_exit = Some(0);
        }
        session.run_lifecycle(now + LIFECYCLE_FAST);
        assert!(session.probe_co_built_with_server);
        assert!(
            session.build.as_ref().map(|b| b.reason) != Some(BuildReason::ProbePrep),
            "joint build must not rebuild probe only for mtime ordering"
        );
        assert!(!session.probe_binary_stale_vs_server());
    }

    #[test]
    fn intentional_stop_suppresses_immediate_recovery_adopt() {
        let mut backend = FakeProcessBackend::new();
        backend.alive.insert(
            44,
            crate::backend::FakeProc {
                kind: crate::backend::FakeKind::Server,
                pending_exit: None,
                identity: Some(crate::backend::ProcessIdentity {
                    exe_path: PathBuf::from("target/debug/purgatory-server.exe"),
                    start_time_secs: 9,
                }),
            },
        );
        backend.discovered = vec![DiscoveredProcess {
            pid: 44,
            exe_path: PathBuf::from("target/debug/purgatory-server.exe"),
            args: Vec::new(),
        }];
        let (mut session, now) = harness("stop-suppress", backend, FakeHealthSource::none());
        assert_eq!(session.state, ServerState::Starting);
        session.command(HubCommand::Stop, now);
        // Still discoverable after kill (Windows exit lag). Recovery must not re-adopt.
        session.backend.discovered = vec![DiscoveredProcess {
            pid: 44,
            exe_path: PathBuf::from("target/debug/purgatory-server.exe"),
            args: Vec::new(),
        }];
        session.backend.alive.insert(
            44,
            crate::backend::FakeProc {
                kind: crate::backend::FakeKind::Server,
                pending_exit: None,
                identity: Some(crate::backend::ProcessIdentity {
                    exe_path: PathBuf::from("target/debug/purgatory-server.exe"),
                    start_time_secs: 9,
                }),
            },
        );
        session.state = ServerState::Stopped;
        session.tracked = None;
        session.recovery_scan(now + RECOVERY_INTERVAL + Duration::from_millis(1));
        assert!(
            session.tracked.is_none(),
            "suppressed identity must not adopt"
        );
        session.backend.alive.remove(&44);
        session.backend.discovered.clear();
        session.prune_suppressed_recovery();
        assert!(session.suppressed_recovery.is_empty());
    }

    #[test]
    fn hub_identity_uses_project_version_not_cargo_package() {
        let paths = test_root("identity-version");
        let identity = CodeIdentity::load(&paths);
        assert_eq!(identity.version, "13.1.0");
        assert!(!identity.display().contains("0.1.0"));
    }

    fn filetime_set(path: &std::path::Path, t: std::time::SystemTime) -> std::io::Result<()> {
        let f = std::fs::File::options().write(true).open(path)?;
        f.set_modified(t)
    }

    #[test]
    fn readiness_failure_clears_queued_clients() {
        let mut backend = FakeProcessBackend::new();
        backend.probe_exit = Some(1);
        let (mut session, now) = harness("clear-queue", backend, FakeHealthSource::none());
        session.pending_clients = 2;
        let now = drive_to_ready(&mut session, now);
        assert_eq!(session.state, ServerState::Verifying);
        session.run_lifecycle(now + READY_TIMEOUT + Duration::from_secs(1));
        assert_eq!(session.state, ServerState::Failed);
        assert_eq!(session.pending_clients, 0);
    }

    #[test]
    fn client_spawn_failure_clears_queue() {
        let mut backend = FakeProcessBackend::new();
        backend.probe_exit = Some(0);
        backend.client_spawn_fail = true;
        let (mut session, now) = harness("client-spawn-fail", backend, FakeHealthSource::healthy());
        let now = drive_to_ready(&mut session, now);
        assert_eq!(session.state, ServerState::Ready);
        session.pending_clients = 1;
        let t = now + CLIENT_STAGGER;
        session.run_lifecycle(t);
        session.run_lifecycle(t + Duration::from_millis(1));
        assert_eq!(session.pending_clients, 0);
        assert!(session.clients.is_empty());
    }

    fn expose_database_process(
        session: &mut HubSession<FakeProcessBackend, FakeHealthSource>,
        pid: u32,
        args: &[&str],
    ) {
        session.backend.discovered.push(DiscoveredProcess {
            pid,
            exe_path: session.paths.server_exe(),
            args: args.iter().map(|arg| (*arg).to_string()).collect(),
        });
    }

    #[test]
    fn database_check_is_not_adopted_as_the_game_server() {
        let (mut session, now) = harness(
            "db-check-adopt",
            FakeProcessBackend::new(),
            FakeHealthSource::none(),
        );
        assert_eq!(
            session.command(HubCommand::DatabaseStatus, now),
            CommandOutcome::Accepted
        );
        let pid = session.database_pid.expect("check process");
        assert_eq!(session.state, ServerState::Stopped);
        assert!(session.tracked.is_none());
        assert!(session.probe_pid.is_none());

        expose_database_process(&mut session, pid, &["--database-status"]);
        let scanned = now + RECOVERY_INTERVAL + Duration::from_millis(1);
        session.run_lifecycle(scanned);
        session.run_lifecycle(scanned + LIFECYCLE_FAST);
        assert_eq!(session.state, ServerState::Stopped);
        assert!(session.tracked.is_none());
        assert!(session.probe_pid.is_none());
        assert!(
            session
                .backend
                .spawn_log
                .iter()
                .all(|line| !line.contains("--probe")),
            "{:?}",
            session.backend.spawn_log
        );

        session.command(HubCommand::Stop, scanned + LIFECYCLE_FAST);
        assert!(
            !session.backend.kill_log.contains(&pid),
            "Stop Server killed the database check: {:?}",
            session.backend.kill_log
        );
        assert!(session.snapshot(scanned).database_busy);

        session.backend.kill_tree(pid);
        session.tick(scanned + RECOVERY_INTERVAL + LIFECYCLE_FAST);
        let snap = session.snapshot(scanned);
        assert!(!snap.database_busy, "database buttons stayed blocked");
        assert_eq!(snap.database_status, "error");
        assert!(
            snap.database_detail.contains(&pid.to_string())
                && snap.database_detail.contains("without a result"),
            "{}",
            snap.database_detail
        );
        let finished = session.activity.view_lines().join("\n");
        assert!(
            finished.contains(&format!("Database check pid {pid} started"))
                && finished.contains(&format!("pid {pid}"))
                && finished.contains("without a result"),
            "{finished}"
        );
        assert_eq!(
            session.command(HubCommand::DatabaseStatus, scanned),
            CommandOutcome::Accepted
        );
    }

    #[test]
    fn reopened_hub_does_not_adopt_a_database_admin_process() {
        let mut backend = FakeProcessBackend::new();
        backend.discovered = vec![DiscoveredProcess {
            pid: 64,
            exe_path: PathBuf::from("target/debug/purgatory-server.exe"),
            args: vec!["--database-status".to_string()],
        }];
        backend.alive.insert(
            64,
            crate::backend::FakeProc {
                kind: crate::backend::FakeKind::Server,
                pending_exit: None,
                identity: None,
            },
        );
        let (mut session, now) = harness("db-reopen", backend, FakeHealthSource::none());
        assert!(session.tracked.is_none());
        assert_eq!(session.state, ServerState::Stopped);
        assert!(session.probe_pid.is_none());
        session.run_lifecycle(now + RECOVERY_INTERVAL + Duration::from_millis(1));
        session.run_lifecycle(now + RECOVERY_INTERVAL + LIFECYCLE_FAST);
        assert_eq!(session.state, ServerState::Stopped);
        assert!(session.tracked.is_none());
        assert!(session.probe_pid.is_none());
        session.command(HubCommand::Stop, now);
        assert!(
            !session.backend.kill_log.contains(&64),
            "{:?}",
            session.backend.kill_log
        );
    }

    #[test]
    fn closed_database_check_is_not_success_and_unknown_admin_is_not_rerun() {
        let (mut session, now) = harness(
            "db-unknown",
            FakeProcessBackend::new(),
            FakeHealthSource::none(),
        );
        assert_eq!(
            session.command(HubCommand::DatabaseStatus, now),
            CommandOutcome::Accepted
        );
        let pid = session.database_pid.expect("check");
        session
            .backend
            .alive
            .get_mut(&pid)
            .expect("alive")
            .pending_exit = Some(0);
        session.tick(now + LIFECYCLE_FAST);
        assert!(!session.snapshot(now).database_busy);
        assert_eq!(session.database_status, "error");
        assert_ne!(session.database_status, "ready");
        let log = session.activity.view_lines().join("\n");
        assert!(
            log.contains(&format!("Database check pid {pid} finished status=error")),
            "{log}"
        );

        assert_eq!(
            session.command(
                HubCommand::DatabaseCreate {
                    user: "alice".into(),
                    admin_password: "admin-secret-value".into(),
                },
                now,
            ),
            CommandOutcome::Accepted
        );
        let create_pid = session.database_pid.expect("create");
        session
            .backend
            .alive
            .get_mut(&create_pid)
            .expect("alive")
            .pending_exit = Some(0);
        session.tick(now + LIFECYCLE_FAST + LIFECYCLE_FAST);
        assert_eq!(session.database_status, "error");
        assert!(
            session
                .backend
                .spawn_log
                .iter()
                .filter(|line| line.contains("--database-create"))
                .count()
                == 1,
            "{:?}",
            session.backend.spawn_log
        );
        assert_eq!(
            session
                .backend
                .spawn_log
                .iter()
                .filter(|line| line.contains("--database-status"))
                .count(),
            1,
            "unknown Create must not start another database command: {:?}",
            session.backend.spawn_log
        );

        assert_eq!(
            session.command(
                HubCommand::DatabaseReset {
                    confirm: "Purgatory_dev".into(),
                    admin_password: "admin-secret-value".into(),
                },
                now,
            ),
            CommandOutcome::Accepted
        );
        let reset_pid = session.database_pid.expect("reset");
        session
            .backend
            .alive
            .get_mut(&reset_pid)
            .expect("alive")
            .pending_exit = Some(0);
        session.tick(now + LIFECYCLE_FAST * 3);
        assert_eq!(session.database_status, "error");
        assert_eq!(
            session
                .backend
                .spawn_log
                .iter()
                .filter(|line| line.contains("--database-reset"))
                .count(),
            1,
            "{:?}",
            session.backend.spawn_log
        );
        assert!(!session.snapshot(now).database_busy);
    }

    #[test]
    fn known_create_still_checks_status_once() {
        let (mut session, now) = harness(
            "db-create-known",
            FakeProcessBackend::new(),
            FakeHealthSource::none(),
        );
        assert_eq!(
            session.command(
                HubCommand::DatabaseCreate {
                    user: "alice".into(),
                    admin_password: "admin-secret-value".into(),
                },
                now,
            ),
            CommandOutcome::Accepted
        );
        let pid = session.database_pid.expect("create");
        std::fs::write(
            session.database_log_path(),
            "PURGATORY database create=created name=Purgatory_dev\n",
        )
        .unwrap();
        session
            .backend
            .alive
            .get_mut(&pid)
            .expect("alive")
            .pending_exit = Some(0);
        session.tick(now + LIFECYCLE_FAST);
        assert_eq!(
            session
                .backend
                .spawn_log
                .iter()
                .filter(|line| line.contains("--database-status"))
                .count(),
            1,
            "{:?}",
            session.backend.spawn_log
        );
        assert_eq!(
            session
                .backend
                .spawn_log
                .iter()
                .filter(|line| line.contains("--database-create"))
                .count(),
            1,
            "{:?}",
            session.backend.spawn_log
        );
        let status_pid = session.database_pid.expect("follow-up check");
        std::fs::write(
            session.database_log_path(),
            "PURGATORY database status=ready name=Purgatory_dev present=true\n",
        )
        .unwrap();
        session
            .backend
            .alive
            .get_mut(&status_pid)
            .expect("alive")
            .pending_exit = Some(0);
        session.tick(now + LIFECYCLE_FAST + LIFECYCLE_FAST);
        assert_eq!(session.database_status, "ready");
        assert!(!session.snapshot(now).database_busy);
        let log = session.activity.view_lines().join("\n");
        assert!(
            log.contains(&format!(
                "Database check pid {status_pid} finished status=ready"
            )),
            "{log}"
        );
    }

    #[test]
    fn hub_launched_processes_inherit_the_local_database_file() {
        let mut backend = FakeProcessBackend::new();
        backend.probe_exit = Some(0);
        let (mut session, now) = harness("db-inherit", backend, FakeHealthSource::none());
        drive_to_ready(&mut session, now);
        let server = captured(&session, "purgatory-server", false);
        assert_runtime_only(&server.1, &server.2);
        assert_eq!(
            session.command(HubCommand::DatabaseStatus, now),
            CommandOutcome::Accepted
        );
        let status = captured(&session, "--database-status", true);
        assert_runtime_only(&status.1, &status.2);
        let status_pid = session.database_pid.expect("status");
        session
            .backend
            .alive
            .get_mut(&status_pid)
            .expect("status alive")
            .pending_exit = Some(0);
        session.tick(now + LIFECYCLE_FAST);
        assert_eq!(
            session.command(
                HubCommand::DatabaseCreate {
                    user: "dev.player".into(),
                    admin_password: "admin-secret-value".into(),
                },
                now,
            ),
            CommandOutcome::Accepted
        );
        let create = captured(&session, "--database-create", true);
        assert!(create.1.iter().any(|(key, value)| {
            key == "PURGATORY_DATABASE_URL"
                && value.contains("/Purgatory_dev")
                && value.contains("purgatory_dev:")
        }));
        assert!(create.1.iter().any(|(key, value)| {
            key == "PURGATORY_DATABASE_MIGRATION_URL" && value.contains("purgatory_migrator:")
        }));
        assert!(create.1.iter().any(|(key, value)| {
            key == "PURGATORY_DATABASE_SCHEMA" && value == "purgatory_game"
        }));
        assert!(
            create
                .1
                .iter()
                .any(|(key, value)| key == "PURGATORY_DEPLOYMENT_ID" && value == "purgatory-dev")
        );
        assert!(create.1.iter().any(|(key, value)| {
            key == "PURGATORY_DATABASE_ADMIN_URL"
                && value.contains("postgres:")
                && value.contains("/postgres")
                && value.contains("admin-secret-value")
        }));
        session.log_hub(
            "leak postgresql://purgatory_dev:runtime-secret-value@127.0.0.1:5432/Purgatory_dev?sslmode=disable runtime-secret-value admin-secret-value",
        );
        let activity = session.activity.view_lines().join("\n");
        assert!(!activity.contains("runtime-secret-value"));
        assert!(!activity.contains("migration-secret-value"));
        assert!(!activity.contains("admin-secret-value"));
        assert!(!activity.contains("postgresql://"));
    }

    #[test]
    fn missing_or_malformed_local_database_file_blocks_start_and_check() {
        let now = Instant::now();
        let mut missing = open_database_file("db-missing-file", None, now);
        assert_eq!(
            missing.command(HubCommand::Start, now),
            CommandOutcome::Ignored
        );
        assert_eq!(
            missing.command(HubCommand::DatabaseStatus, now),
            CommandOutcome::Ignored
        );
        assert!(missing.database_pid.is_none());
        assert!(missing.tracked.is_none());
        let activity = missing.activity.view_lines().join("\n");
        assert!(activity.contains("config/local/database.env"));
        assert!(!activity.contains("postgresql://"));

        let malformed = open_database_file(
            "db-malformed-file",
            Some(
                "PURGATORY_DATABASE_URL=postgresql://purgatory_dev:super-secret-value@127.0.0.1:5432/Purgatory_dev?sslmode=disable\n",
            ),
            now,
        );
        let activity = malformed.activity.view_lines().join("\n");
        assert!(activity.contains("invalid") || activity.contains("required"));
        assert!(!activity.contains("super-secret-value"));
        assert!(!activity.contains("postgresql://"));
    }

    fn open_database_file(
        tag: &str,
        contents: Option<&str>,
        now: Instant,
    ) -> HubSession<FakeProcessBackend, FakeHealthSource> {
        let paths = test_root(tag);
        let file = paths.root.join("config").join("local").join("database.env");
        match contents {
            None => fs::remove_file(&file).unwrap(),
            Some(text) => fs::write(&file, text).unwrap(),
        }
        HubSession::new(
            paths,
            FakeProcessBackend::new(),
            FakeHealthSource::none(),
            Some(PathBuf::from("cargo")),
            now,
        )
        .unwrap()
    }

    fn captured<'a>(
        session: &'a HubSession<FakeProcessBackend, FakeHealthSource>,
        needle: &str,
        database_flag: bool,
    ) -> &'a (String, Vec<(String, String)>, Vec<String>) {
        session
            .backend
            .captured_env
            .iter()
            .rev()
            .find(|(line, _, _)| {
                line.contains("purgatory-server")
                    && line.contains(needle)
                    && (database_flag || !line.contains("--database"))
            })
            .expect("launched process")
    }

    fn assert_runtime_only(env: &[(String, String)], removed: &[String]) {
        assert!(env.iter().any(|(key, value)| {
            key == "PURGATORY_DATABASE_URL"
                && value.contains("purgatory_dev:")
                && value.contains("/Purgatory_dev")
                && value.contains("runtime-secret-value")
        }));
        assert!(env
            .iter()
            .any(|(key, value)| key == "PURGATORY_DATABASE_SCHEMA" && value == "purgatory_game"));
        assert!(
            env.iter()
                .any(|(key, value)| key == "PURGATORY_DEPLOYMENT_ID" && value == "purgatory-dev")
        );
        assert!(env.iter().all(|(key, value)| {
            key != "PURGATORY_DATABASE_MIGRATION_URL"
                && key != "PURGATORY_DATABASE_ADMIN_URL"
                && !value.contains("migration-secret-value")
                && !value.contains("admin-secret-value")
        }));
        assert!(
            removed
                .iter()
                .any(|key| key == "PURGATORY_DATABASE_MIGRATION_URL")
        );
        assert!(
            removed
                .iter()
                .any(|key| key == "PURGATORY_DATABASE_ADMIN_URL")
        );
    }
}

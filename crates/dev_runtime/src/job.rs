//! Explicit lifecycle jobs. One running operation at a time; late results are ignored.

use std::fmt;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct JobId(pub u64);

impl JobId {
    #[must_use]
    pub fn next(self) -> Self {
        Self(self.0.wrapping_add(1))
    }
}

impl fmt::Display for JobId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JobOp {
    Build,
    Start,
    Probe,
    Stop,
    Validate,
    Load,
}

impl JobOp {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Build => "build",
            Self::Start => "start",
            Self::Probe => "probe",
            Self::Stop => "stop",
            Self::Validate => "validate",
            Self::Load => "load",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JobPhase {
    Idle,
    Running { id: JobId, op: JobOp },
    Cancelling { id: JobId, op: JobOp },
}

impl JobPhase {
    #[must_use]
    pub fn running_id(self) -> Option<JobId> {
        match self {
            Self::Idle => None,
            Self::Running { id, .. } | Self::Cancelling { id, .. } => Some(id),
        }
    }

    #[must_use]
    pub fn blocks_start(self) -> bool {
        matches!(
            self,
            Self::Running {
                op: JobOp::Build | JobOp::Start | JobOp::Probe | JobOp::Validate | JobOp::Load,
                ..
            } | Self::Cancelling { .. }
        )
    }

    #[must_use]
    pub fn is_stop(self) -> bool {
        matches!(
            self,
            Self::Running {
                op: JobOp::Stop,
                ..
            } | Self::Cancelling {
                op: JobOp::Stop,
                ..
            }
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HubCommand {
    Start,
    Stop,
    Restart,
    StartValidation {
        spec: crate::validation::ValidationSpec,
    },
    StopValidation,
    StartLoad {
        spec: crate::load::LoadSpec,
    },
    StopLoad,
    AnalyzeLastRun,
    OpenLoadLogs,
    OpenLastReport,
    RequestClients {
        count: u32,
    },
    /// Development-only. Four local clients, each with its own test slot.
    SetMultiplayerTest {
        enabled: bool,
    },
    /// One client that stops at Lobby character select. Not the playable login.
    RequestLobbyFrontend,
    /// Stop one Hub-tracked local client by PID.
    StopClient {
        pid: u32,
    },
    StopClients,
    QualityGate,
    LaunchAnimationLab,
    /// Visible console: `scripts/phase_78_gate.ps1` (Phase 7.8 production performance gate).
    Phase78Gate,
    Rebuild,
    KillAll,
    SetBuildProfile {
        profile: crate::settings::BuildProfile,
    },
    SetLogLevel {
        level: crate::settings::LogLevel,
    },
    /// Clear Hub in-memory activity ring (not disk files).
    ClearActivityLog,
    /// Clear server.log file-tail view (file on disk kept).
    ClearServerLog,
    /// Select which Server Log source the Hub console shows.
    SetServerLogSource {
        source: crate::server_log::ServerLogSource,
    },
    /// Open the current Server Log file (or log directory for All Services).
    OpenServerLog,
    /// Clear client.log file-tail view (file on disk kept).
    ClearClientLog,
    /// Clear load.log file-tail view (file on disk kept).
    ClearLoadLog,
    /// Ask the local development database whether it is initialized.
    DatabaseStatus,
    /// Create `Purgatory_dev` when it is absent and optionally add the first user.
    DatabaseCreate {
        user: String,
        /// PostgreSQL administrator password. Not written to the local file or logs.
        admin_password: String,
    },
    /// Delete and recreate `Purgatory_dev` after the game server has stopped.
    DatabaseReset {
        confirm: String,
        /// PostgreSQL administrator password. Not written to the local file or logs.
        admin_password: String,
    },
    /// Insert one development allowlist username. Does not create a character.
    DatabaseAddUser {
        user: String,
    },
    /// Hub Server Configuration. Applied to the next launch.
    SetWorldLaunch {
        topology: crate::world::WorldTopology,
        channels: u32,
        capacity: u32,
    },
    /// Restart one managed channel process. Director and auth are not restarted alone.
    RestartWorldService {
        key: crate::world::WorldServiceKey,
    },
    /// Stop the Lobby without stopping gameplay channels.
    StopWorldService {
        key: crate::world::WorldServiceKey,
    },
    /// Clear one service's Hub diagnostic line. Does not delete the log file.
    ClearWorldServiceDiagnostic {
        key: crate::world::WorldServiceKey,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommandOutcome {
    Accepted,
    Ignored,
}

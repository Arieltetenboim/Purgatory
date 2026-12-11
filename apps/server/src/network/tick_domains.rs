//! Coarse per-tick domain accounting for Phase 6G.2 capacity characterization.
//!
//! Samples are recorded on the sim thread. When
//! `PURGATORY_CAPACITY_ARTIFACT_DIR` is set, a copy of the window is handed
//! about once per second to a dedicated writer thread over a bounded channel;
//! percentiles, process-resource queries, JSON serialization and file IO all
//! run there. If the writer falls behind, the newest job is dropped: the tick
//! never blocks on artifacts. Domain timings are file artifacts; they do not
//! belong on the UDP `PURGSTAT` datagram.
//!
//! Window percentiles (`*_ms` in `tick_domains.json`, `tick_p99_ms` in
//! `capacity_live.json`) cover only the last [`TICK_DOMAIN_WINDOW_SAMPLES`]
//! ticks. With 120 samples the nearest-rank "p99" is the second-highest
//! sample of the last ~4 s, i.e. a near-max, not a run-long p99. The
//! run-long tick-total distribution is written separately to
//! `tick_total_run.json`.

use std::collections::VecDeque;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::mpsc::{self, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use purgatory_common::{
    CAPACITY_ARTIFACT_DIR_ENV, CAPACITY_TICK_BUDGET_NS, CapacityLiveSnapshot, DomainTimingMs,
    GameplayWorkloadSnapshot, InterestLocalitySnapshot, OwnerShareRow, ProcessResourceSnapshot,
    ReplicationFanoutSnapshot, SaturationEvidence, TICK_DOMAIN_WINDOW_SAMPLES, TickDomainSnapshot,
    TickLeafMicros, TickOwnerId, capacity_detail_enabled, classify_saturation,
    current_process_resources, dominant_owner_from_means, worst_spike_owner_from_max,
};

use super::connection_lifecycle::ConnectionLifecycleBook;
use super::network_pressure::NetworkPressureBook;
use super::replication::WRITER_QUEUE_CAP;
use super::session::SessionTable;
use super::stats::ServerNetStats;

const RING_CAP: usize = TICK_DOMAIN_WINDOW_SAMPLES as usize;
const WRITE_INTERVAL: Duration = Duration::from_secs(1);
/// Artifact jobs waiting for the writer thread. A full queue drops the new job.
const ARTIFACT_QUEUE_CAP: usize = 2;
/// Upper bound on how long shutdown waits for the final artifact write.
const FINAL_WRITE_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug, Default)]
pub struct TickDomainSample {
    pub total: Duration,
    pub commands_input: Duration,
    pub simulation_movement: Duration,
    pub npc_activity: Duration,
    pub gameplay_services: Duration,
    pub scheduler: Duration,
    pub actions: Duration,
    pub effects: Duration,
    pub entity_lifecycle: Duration,
    pub cadence: Duration,
    pub spatial_aoi: Duration,
    pub replication: Duration,
    pub replication_discover: Duration,
    pub replication_policy: Duration,
    pub replication_encode: Duration,
    pub replication_enqueue: Duration,
    pub persistence_enqueue: Duration,
    pub unattributed: Duration,
    pub accounting_error: bool,
}

impl TickDomainSample {
    fn leaf_micros(self) -> TickLeafMicros {
        TickLeafMicros {
            commands_input: us(self.commands_input),
            simulation_movement: us(self.simulation_movement),
            npc_activity: us(self.npc_activity),
            gameplay_services: us(self.gameplay_services),
            scheduler: us(self.scheduler),
            actions: us(self.actions),
            effects: us(self.effects),
            entity_lifecycle: us(self.entity_lifecycle),
            cadence: us(self.cadence),
            spatial_aoi: us(self.spatial_aoi),
            replication: us(self.replication),
            replication_discover: us(self.replication_discover),
            replication_policy: us(self.replication_policy),
            replication_encode: us(self.replication_encode),
            replication_enqueue: us(self.replication_enqueue),
            persistence_enqueue: us(self.persistence_enqueue),
        }
    }

    /// Roll up parents from children when detail is on; compute remainder from leaves only.
    pub fn finalize(&mut self, detail: bool) {
        if detail {
            self.gameplay_services =
                self.scheduler + self.actions + self.effects + self.entity_lifecycle + self.cadence;
            self.replication = self.replication_discover
                + self.replication_policy
                + self.replication_encode
                + self.replication_enqueue;
        } else {
            self.replication += self.replication_discover;
            self.replication_discover = Duration::ZERO;
            self.replication_policy = Duration::ZERO;
            self.replication_encode = Duration::ZERO;
            self.replication_enqueue = Duration::ZERO;
            self.scheduler = Duration::ZERO;
            self.actions = Duration::ZERO;
            self.effects = Duration::ZERO;
            self.entity_lifecycle = Duration::ZERO;
            self.cadence = Duration::ZERO;
        }
        let rem = self.leaf_micros().remainder(us(self.total), detail);
        self.unattributed = Duration::from_micros(rem.unattributed_us);
        self.accounting_error = rem.accounting_error;
    }
}

fn us(d: Duration) -> u64 {
    u64::try_from(d.as_micros()).unwrap_or(u64::MAX)
}

/// Shared handles the artifact writer reads at write time.
#[derive(Clone, Default)]
struct LiveSources {
    stats: Option<Arc<ServerNetStats>>,
    pressure: Option<Arc<NetworkPressureBook>>,
    lifecycle: Option<Arc<ConnectionLifecycleBook>>,
    sessions: Option<Arc<Mutex<SessionTable>>>,
}

/// Copy of the tick-thread window and counters at one instant.
#[derive(Clone, Debug, Default)]
struct DomainWindow {
    samples: Vec<TickDomainSample>,
    wall_secs: f64,
    tick_count: u64,
    tick_overrun_count: u64,
    consecutive_overrun_streak: u64,
    max_overrun: Duration,
    accounting_error_ticks: u64,
}

/// One artifact write, built on the tick thread and executed by the writer.
struct ArtifactJob {
    window: DomainWindow,
    interest_locality: InterestLocalitySnapshot,
    replication_fanout: ReplicationFanoutSnapshot,
    gameplay_workload: GameplayWorkloadSnapshot,
    tick_total_run: Box<RunHistogram>,
    jobs_dropped: u64,
    sources: LiveSources,
    /// Signalled after this job's files are written (shutdown flush).
    done: Option<mpsc::Sender<()>>,
}

pub struct TickDomainAccounting {
    ring: VecDeque<TickDomainSample>,
    cap: usize,
    tick_count: u64,
    tick_overrun_count: u64,
    artifact_dir: Option<PathBuf>,
    writer: Option<SyncSender<ArtifactJob>>,
    jobs_dropped: u64,
    last_write: Option<Instant>,
    run_start: Instant,
    last_interest_locality: InterestLocalitySnapshot,
    last_replication_fanout: ReplicationFanoutSnapshot,
    last_gameplay_workload: GameplayWorkloadSnapshot,
    consecutive_overrun_streak: u64,
    max_overrun: Duration,
    accounting_error_ticks: u64,
    tick_total_run: RunHistogram,
    sources: LiveSources,
}

impl std::fmt::Debug for TickDomainAccounting {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TickDomainAccounting")
            .field("tick_count", &self.tick_count)
            .field("window", &self.ring.len())
            .field("artifact_dir", &self.artifact_dir)
            .field("jobs_dropped", &self.jobs_dropped)
            .finish_non_exhaustive()
    }
}

impl Default for TickDomainAccounting {
    fn default() -> Self {
        Self::new()
    }
}

impl TickDomainAccounting {
    #[must_use]
    pub fn new() -> Self {
        let artifact_dir = std::env::var_os(CAPACITY_ARTIFACT_DIR_ENV).and_then(|v| {
            let p = PathBuf::from(v);
            if p.as_os_str().is_empty() {
                None
            } else {
                let _ = fs::create_dir_all(&p);
                Some(p)
            }
        });
        Self::with_artifact_dir(artifact_dir)
    }

    fn with_artifact_dir(artifact_dir: Option<PathBuf>) -> Self {
        let run_start = Instant::now();
        let writer = artifact_dir
            .clone()
            .and_then(|dir| spawn_artifact_writer(ArtifactWriter::new(dir, run_start)));
        Self {
            ring: VecDeque::with_capacity(RING_CAP),
            cap: RING_CAP,
            tick_count: 0,
            tick_overrun_count: 0,
            artifact_dir,
            writer,
            jobs_dropped: 0,
            last_write: None,
            run_start,
            last_interest_locality: InterestLocalitySnapshot {
                schema: InterestLocalitySnapshot::SCHEMA,
                ..InterestLocalitySnapshot::default()
            },
            last_replication_fanout: ReplicationFanoutSnapshot {
                schema: ReplicationFanoutSnapshot::SCHEMA,
                ..ReplicationFanoutSnapshot::default()
            },
            last_gameplay_workload: GameplayWorkloadSnapshot {
                schema: GameplayWorkloadSnapshot::SCHEMA,
                ..GameplayWorkloadSnapshot::default()
            },
            consecutive_overrun_streak: 0,
            max_overrun: Duration::ZERO,
            accounting_error_ticks: 0,
            tick_total_run: RunHistogram::default(),
            sources: LiveSources::default(),
        }
    }

    pub fn attach_live_sources(
        &mut self,
        stats: Arc<ServerNetStats>,
        pressure: Arc<NetworkPressureBook>,
        lifecycle: Arc<ConnectionLifecycleBook>,
        sessions: Arc<Mutex<SessionTable>>,
    ) {
        self.sources = LiveSources {
            stats: Some(stats),
            pressure: Some(pressure),
            lifecycle: Some(lifecycle),
            sessions: Some(sessions),
        };
    }

    pub fn note_interest_locality(&mut self, snap: InterestLocalitySnapshot) {
        self.last_interest_locality = snap;
    }

    pub fn note_replication_fanout(&mut self, snap: ReplicationFanoutSnapshot) {
        self.last_replication_fanout = snap;
    }

    pub fn note_gameplay_workload(&mut self, snap: GameplayWorkloadSnapshot) {
        self.last_gameplay_workload = snap;
    }

    /// True when artifact files are being written (writer thread running).
    #[must_use]
    #[cfg(test)]
    fn artifacts_enabled(&self) -> bool {
        self.writer.is_some()
    }

    #[must_use]
    pub fn artifact_dir(&self) -> Option<&Path> {
        self.artifact_dir.as_deref()
    }

    pub fn note_overrun(&mut self) {
        self.tick_overrun_count = self.tick_overrun_count.saturating_add(1);
    }

    #[cfg(test)]
    pub fn push(&mut self, sample: TickDomainSample) {
        self.push_with(sample, |_| {});
    }

    /// Record one tick. `refresh_snapshots` runs only on the tick that hands
    /// an artifact job to the writer, right before the job is built: the
    /// `note_*` snapshots copy and sort rings, and nothing else reads them.
    pub fn push_with(
        &mut self,
        sample: TickDomainSample,
        refresh_snapshots: impl FnOnce(&mut Self),
    ) {
        self.tick_count = self.tick_count.saturating_add(1);
        let budget = Duration::from_nanos(CAPACITY_TICK_BUDGET_NS);
        if sample.total > budget {
            self.consecutive_overrun_streak = self.consecutive_overrun_streak.saturating_add(1);
            self.max_overrun = self.max_overrun.max(sample.total.saturating_sub(budget));
        } else {
            self.consecutive_overrun_streak = 0;
        }
        if sample.accounting_error {
            self.accounting_error_ticks = self.accounting_error_ticks.saturating_add(1);
        }
        self.tick_total_run.record(us(sample.total));
        if self.ring.len() >= self.cap {
            self.ring.pop_front();
        }
        self.ring.push_back(sample);
        if self.writer.is_none() {
            return;
        }
        let now = Instant::now();
        if self
            .last_write
            .is_some_and(|t| now.saturating_duration_since(t) < WRITE_INTERVAL)
        {
            return;
        }
        self.last_write = Some(now);
        refresh_snapshots(self);
        self.write(false);
    }

    /// Final write at shutdown. Waits (bounded) for the writer to finish it.
    /// Call the `note_*` methods first so the final snapshots are current.
    pub fn force_write(&mut self) {
        if self.writer.is_none() {
            return;
        }
        self.last_write = Some(Instant::now());
        self.write(true);
    }

    fn write(&mut self, force: bool) {
        let (done_tx, done_rx) = if force {
            let (tx, rx) = mpsc::channel();
            (Some(tx), Some(rx))
        } else {
            (None, None)
        };
        let job = ArtifactJob {
            window: self.window(),
            interest_locality: self.last_interest_locality.clone(),
            replication_fanout: self.last_replication_fanout.clone(),
            gameplay_workload: self.last_gameplay_workload.clone(),
            tick_total_run: Box::new(self.tick_total_run.clone()),
            jobs_dropped: self.jobs_dropped,
            sources: self.sources.clone(),
            done: done_tx,
        };
        if force {
            self.send_final(job);
            if let Some(rx) = done_rx {
                let _ = rx.recv_timeout(FINAL_WRITE_TIMEOUT);
            }
        } else {
            self.send_or_drop(job);
        }
    }

    /// Tick path: never block. A full queue drops this (newest) job.
    fn send_or_drop(&mut self, job: ArtifactJob) {
        let Some(tx) = &self.writer else {
            return;
        };
        match tx.try_send(job) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) => {
                self.jobs_dropped = self.jobs_dropped.saturating_add(1);
            }
            Err(TrySendError::Disconnected(_)) => {
                eprintln!("PURGATORY capacity artifact writer stopped; artifacts disabled");
                self.writer = None;
            }
        }
    }

    /// Shutdown path: retry until the queue has room, bounded by the timeout.
    fn send_final(&mut self, mut job: ArtifactJob) {
        let Some(tx) = &self.writer else {
            return;
        };
        let deadline = Instant::now() + FINAL_WRITE_TIMEOUT;
        loop {
            match tx.try_send(job) {
                Ok(()) => return,
                Err(TrySendError::Full(back)) if Instant::now() < deadline => {
                    job = back;
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(_) => {
                    eprintln!("PURGATORY final capacity artifact write was not queued");
                    return;
                }
            }
        }
    }

    fn window(&self) -> DomainWindow {
        DomainWindow {
            samples: self.ring.iter().copied().collect(),
            wall_secs: self.run_start.elapsed().as_secs_f64(),
            tick_count: self.tick_count,
            tick_overrun_count: self.tick_overrun_count,
            consecutive_overrun_streak: self.consecutive_overrun_streak,
            max_overrun: self.max_overrun,
            accounting_error_ticks: self.accounting_error_ticks,
        }
    }

    #[cfg(test)]
    #[must_use]
    pub fn snapshot_domains(&self) -> TickDomainSnapshot {
        snapshot_domains(&self.window())
    }
}

fn spawn_artifact_writer(mut writer: ArtifactWriter) -> Option<SyncSender<ArtifactJob>> {
    let (tx, rx) = mpsc::sync_channel::<ArtifactJob>(ARTIFACT_QUEUE_CAP);
    let spawned = std::thread::Builder::new()
        .name("purgatory-capacity-artifacts".into())
        .spawn(move || {
            for job in rx {
                writer.write(&job);
                if let Some(done) = job.done {
                    let _ = done.send(());
                }
            }
        });
    match spawned {
        Ok(_) => Some(tx),
        Err(err) => {
            eprintln!("PURGATORY capacity artifact writer failed to start: {err}");
            None
        }
    }
}

/// Writer-thread state: process-resource deltas and file output.
struct ArtifactWriter {
    dir: PathBuf,
    run_start: Instant,
    mem_start_bytes: u64,
    mem_peak_bytes: u64,
    last_cpu_time_secs: f64,
    last_cpu_wall: Instant,
    logical_cpus: u32,
    last_cpu_util_pct: f64,
    last_cpu_delta_secs: f64,
    last_cpu_interval_secs: f64,
    cpu_utilization_peak_pct: f64,
}

impl ArtifactWriter {
    fn new(dir: PathBuf, run_start: Instant) -> Self {
        let res = current_process_resources();
        let mem_start = res.map(|r| r.memory.working_set_bytes).unwrap_or(0);
        let cpu0 = res.map(|r| r.cpu.cpu_time_secs).unwrap_or(0.0);
        let cpus = res
            .map(|r| r.cpu.logical_cpus)
            .unwrap_or_else(purgatory_common::logical_cpu_count)
            .max(1);
        Self {
            dir,
            run_start,
            mem_start_bytes: mem_start,
            mem_peak_bytes: mem_start,
            last_cpu_time_secs: cpu0,
            last_cpu_wall: Instant::now(),
            logical_cpus: cpus,
            last_cpu_util_pct: 0.0,
            last_cpu_delta_secs: 0.0,
            last_cpu_interval_secs: 0.0,
            cpu_utilization_peak_pct: 0.0,
        }
    }

    fn write(&mut self, job: &ArtifactJob) {
        let dir = self.dir.clone();
        let res = current_process_resources();
        self.refresh_resources(res);
        let domains = snapshot_domains(&job.window);
        let resources = self.snapshot_resources(res);
        let connected = connected_sessions(&job.sources);
        if let (Some(stats), Some(pressure)) = (&job.sources.stats, &job.sources.pressure) {
            pressure.note_counters(
                stats.bytes_in.load(Ordering::Relaxed),
                stats.bytes_out.load(Ordering::Relaxed),
            );
        }
        let net = job
            .sources
            .pressure
            .as_ref()
            .map(|p| p.snapshot(domains.wall_secs, connected));
        let life = job.sources.lifecycle.as_ref().map(|b| b.snapshot());
        let live = snapshot_live(&job.sources, &domains, &resources, net.as_ref(), connected);
        let run = TickTotalRunSnapshot::from_histogram(
            &job.tick_total_run,
            domains.wall_secs,
            job.jobs_dropped,
        );
        let _ = write_json(&dir.join("tick_domains.json"), &domains);
        let _ = write_json(&dir.join("tick_total_run.json"), &run);
        let _ = write_json(&dir.join("process_resources.json"), &resources);
        let _ = write_json(&dir.join("aoi_locality.json"), &job.interest_locality);
        let _ = write_json(
            &dir.join("replication_fanout.json"),
            &job.replication_fanout,
        );
        if let Some(net) = &net {
            let _ = write_json(&dir.join("network_pressure.json"), net);
            let _ = append_ndjson(&dir.join("network_pressure.ndjson"), net);
        }
        if let Some(life) = &life {
            let _ = write_json(&dir.join("connection_lifecycle.json"), life);
            let _ = append_ndjson(&dir.join("connection_lifecycle.ndjson"), life);
        }
        let _ = write_json(&dir.join("capacity_live.json"), &live);
        let mut workload = job.gameplay_workload.clone();
        workload.schema = GameplayWorkloadSnapshot::SCHEMA;
        workload.wall_secs = domains.wall_secs;
        let _ = write_json(&dir.join("gameplay_workload.json"), &workload);
        let _ = append_ndjson(&dir.join("tick_domains.ndjson"), &domains);
        let _ = append_ndjson(&dir.join("gameplay_workload.ndjson"), &workload);
        let _ = append_ndjson(&dir.join("process_resources.ndjson"), &resources);
        let _ = append_ndjson(&dir.join("aoi_locality.ndjson"), &job.interest_locality);
        let _ = append_ndjson(
            &dir.join("replication_fanout.ndjson"),
            &job.replication_fanout,
        );
    }

    fn refresh_resources(&mut self, res: Option<purgatory_common::ProcessResources>) {
        let Some(res) = res else {
            return;
        };
        self.mem_peak_bytes = self.mem_peak_bytes.max(res.memory.working_set_bytes);
        self.mem_peak_bytes = self.mem_peak_bytes.max(res.memory.peak_working_set_bytes);
        self.logical_cpus = res.cpu.logical_cpus.max(1);
        let now = Instant::now();
        let wall = now
            .saturating_duration_since(self.last_cpu_wall)
            .as_secs_f64();
        let delta = (res.cpu.cpu_time_secs - self.last_cpu_time_secs).max(0.0);
        if wall > 0.0 {
            // 100% = one logical CPU fully busy.
            self.last_cpu_util_pct = (delta / wall) * 100.0;
            self.last_cpu_delta_secs = delta;
            self.last_cpu_interval_secs = wall;
            self.cpu_utilization_peak_pct =
                self.cpu_utilization_peak_pct.max(self.last_cpu_util_pct);
        }
        self.last_cpu_time_secs = res.cpu.cpu_time_secs;
        self.last_cpu_wall = now;
    }

    fn snapshot_resources(
        &self,
        res: Option<purgatory_common::ProcessResources>,
    ) -> ProcessResourceSnapshot {
        let ws = res.map(|r| r.memory.working_set_bytes).unwrap_or(0);
        let cpus = self.logical_cpus.max(1);
        let raw = self.last_cpu_util_pct;
        ProcessResourceSnapshot {
            schema: ProcessResourceSnapshot::SCHEMA,
            wall_secs: self.run_start.elapsed().as_secs_f64(),
            logical_cpus: cpus,
            working_set_bytes: ws,
            working_set_peak_bytes: self.mem_peak_bytes.max(ws),
            working_set_start_bytes: self.mem_start_bytes,
            cpu_time_secs: self.last_cpu_time_secs,
            cpu_utilization_pct: raw,
            cpu_normalized_per_logical_pct: raw / f64::from(cpus),
            cpu_utilization_peak_pct: self.cpu_utilization_peak_pct.max(raw),
            cpu_time_delta_secs: self.last_cpu_delta_secs,
            sample_interval_secs: self.last_cpu_interval_secs,
            working_set_delta_bytes: ws as i64 - self.mem_start_bytes as i64,
            thread_count: res.and_then(|r| r.thread_count),
            handle_count: res.and_then(|r| r.handle_count),
        }
    }
}

fn connected_sessions(sources: &LiveSources) -> u64 {
    sources
        .sessions
        .as_ref()
        .map(|s| {
            s.lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .len() as u64
        })
        .unwrap_or(0)
}

fn snapshot_domains(window: &DomainWindow) -> TickDomainSnapshot {
    let ring = window.samples.as_slice();
    let detail = capacity_detail_enabled();
    let tick_total = percentile_field(ring, |s| s.total);
    let budget_ms = CAPACITY_TICK_BUDGET_NS as f64 / 1_000_000.0;
    let wall = window.wall_secs;
    let achieved = if wall > 0.0 {
        window.tick_count as f64 / wall
    } else {
        0.0
    };
    let utilization = if budget_ms > 0.0 {
        (tick_total.mean_ms / budget_ms) * 100.0
    } else {
        0.0
    };
    let remaining = (budget_ms - tick_total.mean_ms).max(0.0);
    let (dominant, spike) = owner_labels(ring, detail, &tick_total);
    TickDomainSnapshot {
        schema: TickDomainSnapshot::SCHEMA,
        wall_secs: wall,
        tick_count: window.tick_count,
        tick_overrun_count: window.tick_overrun_count,
        window_samples: TICK_DOMAIN_WINDOW_SAMPLES,
        detail_enabled: detail,
        tick_budget_ms: budget_ms,
        tick_utilization_pct: utilization,
        tick_remaining_mean_ms: remaining,
        consecutive_overrun_streak: window.consecutive_overrun_streak,
        max_overrun_ms: window.max_overrun.as_secs_f64() * 1000.0,
        achieved_tick_hz: achieved,
        accounting_error_ticks: window.accounting_error_ticks,
        dominant_owner: dominant,
        worst_spike_owner: spike,
        tick_total,
        commands_input: percentile_field(ring, |s| s.commands_input),
        simulation_movement: percentile_field(ring, |s| s.simulation_movement),
        npc_activity: percentile_field(ring, |s| s.npc_activity),
        gameplay_services: percentile_field(ring, |s| s.gameplay_services),
        spatial_aoi: percentile_field(ring, |s| s.spatial_aoi),
        replication: percentile_field(ring, |s| s.replication),
        persistence_enqueue: percentile_field(ring, |s| s.persistence_enqueue),
        scheduler: percentile_field(ring, |s| s.scheduler),
        actions: percentile_field(ring, |s| s.actions),
        effects: percentile_field(ring, |s| s.effects),
        entity_lifecycle: percentile_field(ring, |s| s.entity_lifecycle),
        cadence: percentile_field(ring, |s| s.cadence),
        replication_discover: percentile_field(ring, |s| s.replication_discover),
        replication_policy: percentile_field(ring, |s| s.replication_policy),
        replication_encode: percentile_field(ring, |s| s.replication_encode),
        replication_enqueue: percentile_field(ring, |s| s.replication_enqueue),
        unattributed: percentile_field(ring, |s| s.unattributed),
    }
}

fn owner_labels(
    ring: &[TickDomainSample],
    detail: bool,
    tick_total: &DomainTimingMs,
) -> (Option<TickOwnerId>, Option<TickOwnerId>) {
    if ring.is_empty() || tick_total.mean_ms <= 0.0 {
        return (None, None);
    }
    let means = mean_shares(ring, detail);
    let spikes = max_shares(ring, detail);
    (
        dominant_owner_from_means(&means),
        worst_spike_owner_from_max(&spikes),
    )
}

fn mean_shares(ring: &[TickDomainSample], detail: bool) -> Vec<(TickOwnerId, f64)> {
    let n = ring.len() as f64;
    if n <= 0.0 {
        return Vec::new();
    }
    let mut acc = TickLeafMicros::default();
    let mut unattr = 0u64;
    for s in ring {
        let leaf = s.leaf_micros();
        acc.commands_input = acc.commands_input.saturating_add(leaf.commands_input);
        acc.simulation_movement = acc
            .simulation_movement
            .saturating_add(leaf.simulation_movement);
        acc.npc_activity = acc.npc_activity.saturating_add(leaf.npc_activity);
        acc.gameplay_services = acc.gameplay_services.saturating_add(leaf.gameplay_services);
        acc.scheduler = acc.scheduler.saturating_add(leaf.scheduler);
        acc.actions = acc.actions.saturating_add(leaf.actions);
        acc.effects = acc.effects.saturating_add(leaf.effects);
        acc.entity_lifecycle = acc.entity_lifecycle.saturating_add(leaf.entity_lifecycle);
        acc.cadence = acc.cadence.saturating_add(leaf.cadence);
        acc.spatial_aoi = acc.spatial_aoi.saturating_add(leaf.spatial_aoi);
        acc.replication = acc.replication.saturating_add(leaf.replication);
        acc.replication_discover = acc
            .replication_discover
            .saturating_add(leaf.replication_discover);
        acc.replication_policy = acc
            .replication_policy
            .saturating_add(leaf.replication_policy);
        acc.replication_encode = acc
            .replication_encode
            .saturating_add(leaf.replication_encode);
        acc.replication_enqueue = acc
            .replication_enqueue
            .saturating_add(leaf.replication_enqueue);
        acc.persistence_enqueue = acc
            .persistence_enqueue
            .saturating_add(leaf.persistence_enqueue);
        unattr = unattr.saturating_add(us(s.unattributed));
    }
    acc.leaf_pairs(detail, unattr)
        .into_iter()
        .map(|(id, sum)| (id, sum as f64 / n))
        .collect()
}

fn max_shares(ring: &[TickDomainSample], detail: bool) -> Vec<(TickOwnerId, f64)> {
    let mut max_us: Vec<(TickOwnerId, u64)> = Vec::new();
    for s in ring {
        for (id, v) in s.leaf_micros().leaf_pairs(detail, us(s.unattributed)) {
            if let Some(slot) = max_us.iter_mut().find(|(oid, _)| *oid == id) {
                slot.1 = slot.1.max(v);
            } else {
                max_us.push((id, v));
            }
        }
    }
    max_us.into_iter().map(|(id, v)| (id, v as f64)).collect()
}

fn snapshot_live(
    sources: &LiveSources,
    domains: &TickDomainSnapshot,
    resources: &ProcessResourceSnapshot,
    net: Option<&purgatory_common::NetworkPressureSnapshot>,
    connected: u64,
) -> CapacityLiveSnapshot {
    let write_drain_p99_ms = net.map(|n| n.write_drain.p99 / 1000.0).unwrap_or(0.0);
    let queue_max = net
        .map(|n| n.writer_queue_depth_max)
        .or_else(|| {
            sources
                .stats
                .as_ref()
                .map(|s| s.replication_queue_depth_max.load(Ordering::Relaxed))
        })
        .unwrap_or(0);
    let enqueue_fail = net.map(|n| n.writer_queue_push_fail_total).unwrap_or(0);
    let admission_refused = sources
        .stats
        .as_ref()
        .map(|s| s.admission_refused.load(Ordering::Relaxed))
        .unwrap_or(0);
    let admission_cap = sources
        .stats
        .as_ref()
        .map(|s| s.admission_cap.load(Ordering::Relaxed))
        .unwrap_or(0);
    let entities = sources
        .stats
        .as_ref()
        .map(|s| s.active_player_entities.load(Ordering::Relaxed))
        .unwrap_or(0);
    let evidence = SaturationEvidence {
        consecutive_overrun_streak: domains.consecutive_overrun_streak,
        tick_utilization_pct: domains.tick_utilization_pct,
        dominant_owner: domains.dominant_owner,
        writer_queue_push_fail_total: enqueue_fail,
        writer_queue_depth_max: queue_max,
        writer_queue_cap: WRITER_QUEUE_CAP as u64,
        write_drain_p99_ms,
        tick_budget_ms: domains.tick_budget_ms,
        admission_refused_total: admission_refused,
        connected_sessions: connected,
        admission_cap,
        harness_timeouts: 0,
        harness_snapshot_starvation_samples: 0,
    };
    let owners = owner_rows(domains);
    CapacityLiveSnapshot {
        schema: CapacityLiveSnapshot::SCHEMA,
        available: true,
        wall_secs: domains.wall_secs,
        classification_is_heuristic: true,
        saturation_class: classify_saturation(&evidence),
        dominant_owner: domains.dominant_owner,
        worst_spike_owner: domains.worst_spike_owner,
        tick_p95_ms: domains.tick_total.p95_ms,
        tick_p99_ms: domains.tick_total.p99_ms,
        tick_max_ms: domains.tick_total.max_ms,
        tick_utilization_pct: domains.tick_utilization_pct,
        tick_overrun_count: domains.tick_overrun_count,
        consecutive_overrun_streak: domains.consecutive_overrun_streak,
        cpu_utilization_pct: resources.cpu_utilization_pct,
        cpu_normalized_per_logical_pct: resources.cpu_normalized_per_logical_pct,
        working_set_bytes: resources.working_set_bytes,
        bytes_in_per_sec: net.map(|n| n.bytes_in_per_sec).unwrap_or(0.0),
        bytes_out_per_sec: net.map(|n| n.bytes_out_per_sec).unwrap_or(0.0),
        connected_sessions: connected,
        entities,
        writer_queue_depth_max: queue_max,
        writer_queue_push_fail_total: enqueue_fail,
        write_drain_p99_ms,
        unattributed_mean_ms: domains.unattributed.mean_ms,
        accounting_error_ticks: domains.accounting_error_ticks,
        owners,
    }
}

fn owner_rows(domains: &TickDomainSnapshot) -> Vec<OwnerShareRow> {
    let detail = domains.detail_enabled;
    let total = domains.tick_total.mean_ms.max(1e-9);
    let p99 = |t: DomainTimingMs| t.p99_ms;
    let mut rows = vec![
        (TickOwnerId::CommandsInput, domains.commands_input),
        (TickOwnerId::SimulationMovement, domains.simulation_movement),
        (TickOwnerId::NpcActivity, domains.npc_activity),
        (TickOwnerId::SpatialAoi, domains.spatial_aoi),
        (TickOwnerId::PersistenceEnqueue, domains.persistence_enqueue),
        (TickOwnerId::Unattributed, domains.unattributed),
    ];
    if detail {
        rows.extend([
            (TickOwnerId::Scheduler, domains.scheduler),
            (TickOwnerId::Actions, domains.actions),
            (TickOwnerId::Effects, domains.effects),
            (TickOwnerId::EntityLifecycle, domains.entity_lifecycle),
            (TickOwnerId::Cadence, domains.cadence),
            (
                TickOwnerId::ReplicationDiscover,
                domains.replication_discover,
            ),
            (TickOwnerId::ReplicationPolicy, domains.replication_policy),
            (TickOwnerId::ReplicationEncode, domains.replication_encode),
            (TickOwnerId::ReplicationEnqueue, domains.replication_enqueue),
        ]);
    } else {
        rows.extend([
            (TickOwnerId::GameplayServices, domains.gameplay_services),
            (TickOwnerId::Replication, domains.replication),
        ]);
    }
    rows.into_iter()
        .map(|(owner, timing)| OwnerShareRow {
            owner,
            mean_ms: timing.mean_ms,
            p99_ms: p99(timing),
            share_pct: (timing.mean_ms / total) * 100.0,
        })
        .collect()
}

/// Run-long tick-total distribution in log-linear microsecond buckets
/// (32 sub-buckets per power of two: reported percentiles overstate the
/// true value by at most ~1/32, and never exceed the exact max).
#[derive(Clone, Debug)]
struct RunHistogram {
    counts: Vec<u64>,
    count: u64,
    sum_us: u128,
    max_us: u64,
}

const HIST_SUB_BITS: u32 = 5;
const HIST_SUB: u64 = 1 << HIST_SUB_BITS;
/// Values are clamped to `u32::MAX` µs (~71 min), far beyond any tick.
const HIST_BUCKETS: usize = (HIST_SUB + (32 - HIST_SUB_BITS as u64) * HIST_SUB) as usize;

impl Default for RunHistogram {
    fn default() -> Self {
        Self {
            counts: vec![0; HIST_BUCKETS],
            count: 0,
            sum_us: 0,
            max_us: 0,
        }
    }
}

impl RunHistogram {
    fn bucket_of(v: u64) -> usize {
        let v = v.min(u64::from(u32::MAX));
        if v < HIST_SUB {
            return v as usize;
        }
        let shift = (63 - v.leading_zeros()) - HIST_SUB_BITS;
        let sub = (v >> shift) - HIST_SUB;
        (HIST_SUB + u64::from(shift) * HIST_SUB + sub) as usize
    }

    /// Largest value that maps to bucket `i`.
    fn bucket_high(i: usize) -> u64 {
        let i = i as u64;
        if i < HIST_SUB {
            return i;
        }
        let shift = (i - HIST_SUB) / HIST_SUB;
        let sub = (i - HIST_SUB) % HIST_SUB;
        ((HIST_SUB + sub + 1) << shift) - 1
    }

    fn record(&mut self, v: u64) {
        let i = Self::bucket_of(v);
        if let Some(slot) = self.counts.get_mut(i) {
            *slot = slot.saturating_add(1);
        }
        self.count = self.count.saturating_add(1);
        self.sum_us = self.sum_us.saturating_add(u128::from(v));
        self.max_us = self.max_us.max(v);
    }

    /// Nearest-rank percentile (same rank rule as the window percentiles).
    fn percentile_us(&self, p: f64) -> u64 {
        if self.count == 0 {
            return 0;
        }
        let rank = ((self.count - 1) as f64 * p).round() as u64;
        let mut seen = 0u64;
        for (i, c) in self.counts.iter().enumerate() {
            seen = seen.saturating_add(*c);
            if seen > rank {
                return Self::bucket_high(i).min(self.max_us);
            }
        }
        self.max_us
    }
}

/// `tick_total_run.json`: whole-run tick-total distribution. A new artifact;
/// existing window fields keep their names and meaning.
#[derive(Debug, serde::Serialize)]
struct TickTotalRunSnapshot {
    schema: u32,
    wall_secs: f64,
    sample_count: u64,
    mean_ms: f64,
    p50_ms: f64,
    p95_ms: f64,
    p99_ms: f64,
    max_ms: f64,
    /// Upper bound on percentile overstatement from bucketing.
    bucket_relative_error: f64,
    /// Artifact jobs dropped because the writer thread fell behind.
    artifact_jobs_dropped: u64,
}

impl TickTotalRunSnapshot {
    const SCHEMA: u32 = 1;

    fn from_histogram(h: &RunHistogram, wall_secs: f64, jobs_dropped: u64) -> Self {
        let mean_us = if h.count == 0 {
            0.0
        } else {
            h.sum_us as f64 / h.count as f64
        };
        Self {
            schema: Self::SCHEMA,
            wall_secs,
            sample_count: h.count,
            mean_ms: mean_us / 1000.0,
            p50_ms: micros_to_ms(h.percentile_us(0.50)),
            p95_ms: micros_to_ms(h.percentile_us(0.95)),
            p99_ms: micros_to_ms(h.percentile_us(0.99)),
            max_ms: micros_to_ms(h.max_us),
            bucket_relative_error: 1.0 / HIST_SUB as f64,
            artifact_jobs_dropped: jobs_dropped,
        }
    }
}

/// Window percentiles over the last [`TICK_DOMAIN_WINDOW_SAMPLES`] ticks,
/// nearest rank `round((n - 1) * p)`. With n = 120, `p99_ms` is index 118:
/// the second-highest sample in the window, effectively a recent near-max.
fn percentile_field(
    ring: &[TickDomainSample],
    pick: impl Fn(&TickDomainSample) -> Duration,
) -> DomainTimingMs {
    if ring.is_empty() {
        return DomainTimingMs::default();
    }
    let mut us: Vec<u64> = ring
        .iter()
        .map(|s| u64::try_from(pick(s).as_micros()).unwrap_or(u64::MAX))
        .collect();
    us.sort_unstable();
    let n = us.len();
    let mean = us.iter().sum::<u64>() / n as u64;
    let idx = |p: f64| -> u64 {
        let i = ((n as f64 - 1.0) * p).round() as usize;
        us[i.min(n - 1)]
    };
    DomainTimingMs {
        mean_ms: micros_to_ms(mean),
        p50_ms: micros_to_ms(idx(0.50)),
        p95_ms: micros_to_ms(idx(0.95)),
        p99_ms: micros_to_ms(idx(0.99)),
        max_ms: micros_to_ms(*us.last().unwrap()),
        sample_count: n as u64,
    }
}

fn micros_to_ms(v: u64) -> f64 {
    v as f64 / 1000.0
}

fn write_json<T: serde::Serialize>(path: &Path, value: &T) -> Result<(), String> {
    let body = serde_json::to_vec_pretty(value).map_err(|e| e.to_string())?;
    fs::write(path, body).map_err(|e| e.to_string())
}

fn append_ndjson<T: serde::Serialize>(path: &Path, value: &T) -> Result<(), String> {
    let mut line = serde_json::to_vec(value).map_err(|e| e.to_string())?;
    line.push(b'\n');
    let mut f = OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map_err(|e| e.to_string())?;
    f.write_all(&line).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_ring_snapshot_is_zero() {
        let acc = TickDomainAccounting::new();
        let snap = acc.snapshot_domains();
        assert_eq!(snap.tick_total.sample_count, 0);
        assert_eq!(snap.schema, TickDomainSnapshot::SCHEMA);
        assert_eq!(snap.window_samples, TICK_DOMAIN_WINDOW_SAMPLES);
    }

    #[test]
    fn finalize_detail_does_not_double_count_parents() {
        let mut s = TickDomainSample {
            total: Duration::from_micros(1000),
            commands_input: Duration::from_micros(100),
            simulation_movement: Duration::from_micros(200),
            scheduler: Duration::from_micros(50),
            actions: Duration::from_micros(20),
            spatial_aoi: Duration::from_micros(300),
            replication_discover: Duration::from_micros(40),
            replication_policy: Duration::from_micros(30),
            replication_encode: Duration::from_micros(20),
            replication_enqueue: Duration::from_micros(10),
            persistence_enqueue: Duration::from_micros(10),
            ..TickDomainSample::default()
        };
        s.finalize(true);
        assert!(!s.accounting_error);
        assert_eq!(us(s.gameplay_services), 70);
        assert_eq!(us(s.replication), 100);
        assert_eq!(us(s.unattributed), 220);
    }

    #[test]
    fn finalize_overlap_sets_accounting_error() {
        let mut s = TickDomainSample {
            total: Duration::from_micros(10),
            commands_input: Duration::from_micros(80),
            simulation_movement: Duration::from_micros(80),
            ..TickDomainSample::default()
        };
        s.finalize(false);
        assert!(s.accounting_error);
        assert_eq!(us(s.unattributed), 0);
    }

    #[test]
    fn push_updates_percentiles() {
        let mut acc = TickDomainAccounting::new();
        for i in 1..=10u64 {
            acc.push(TickDomainSample {
                total: Duration::from_micros(i * 1000),
                commands_input: Duration::from_micros(i * 100),
                simulation_movement: Duration::from_micros(i * 200),
                gameplay_services: Duration::from_micros(i * 50),
                spatial_aoi: Duration::from_micros(i * 300),
                replication: Duration::from_micros(i * 250),
                persistence_enqueue: Duration::from_micros(10),
                ..TickDomainSample::default()
            });
        }
        let snap = acc.snapshot_domains();
        assert_eq!(snap.tick_count, 10);
        assert_eq!(snap.tick_total.sample_count, 10);
        assert!(snap.tick_total.p99_ms >= snap.tick_total.p50_ms);
        assert!(snap.spatial_aoi.max_ms >= snap.commands_input.max_ms);
    }

    fn sample_us(total: u64) -> TickDomainSample {
        TickDomainSample {
            total: Duration::from_micros(total),
            ..TickDomainSample::default()
        }
    }

    #[test]
    fn ring_keeps_last_window_in_order() {
        let mut acc = TickDomainAccounting::with_artifact_dir(None);
        let n = RING_CAP as u64 + 10;
        for i in 1..=n {
            acc.push(sample_us(i));
        }
        let window = acc.window();
        assert_eq!(window.samples.len(), RING_CAP);
        assert_eq!(window.samples[0].total, Duration::from_micros(11));
        assert_eq!(window.samples[RING_CAP - 1].total, Duration::from_micros(n));
        assert_eq!(window.tick_count, n);
        assert!(!acc.artifacts_enabled(), "no writer without artifact dir");
    }

    #[test]
    fn run_histogram_buckets_bound_relative_error() {
        let mut prev = 0usize;
        for v in (0..200_000u64).chain([u64::from(u32::MAX), u64::MAX]) {
            let b = RunHistogram::bucket_of(v);
            assert!(b < HIST_BUCKETS, "bucket {b} out of range for {v}");
            assert!(b >= prev || v > 200_000, "buckets must be monotonic");
            prev = b;
            let high = RunHistogram::bucket_high(b);
            let clamped = v.min(u64::from(u32::MAX));
            assert!(high >= clamped, "bucket_high {high} < value {clamped}");
            let err = (high - clamped) as f64 / clamped.max(1) as f64;
            assert!(err <= 1.0 / HIST_SUB as f64, "error {err} for {v}");
        }
    }

    #[test]
    fn run_histogram_percentiles_track_whole_run() {
        let mut h = RunHistogram::default();
        for v in 1..=10_000u64 {
            h.record(v);
        }
        assert_eq!(h.count, 10_000);
        assert_eq!(h.max_us, 10_000);
        let p99 = h.percentile_us(0.99);
        assert!((9_900..=9_900 + 9_900 / 32).contains(&p99), "p99={p99}");
        let p50 = h.percentile_us(0.50);
        assert!((5_000..=5_000 + 5_000 / 32).contains(&p50), "p50={p50}");
        assert_eq!(h.percentile_us(1.0), 10_000);
        assert_eq!(RunHistogram::default().percentile_us(0.99), 0);
    }

    #[test]
    fn full_artifact_queue_drops_newest_without_blocking() {
        let mut acc = TickDomainAccounting::with_artifact_dir(None);
        // Writer that never drains: the queue fills and later jobs drop.
        let (tx, rx) = mpsc::sync_channel::<ArtifactJob>(ARTIFACT_QUEUE_CAP);
        acc.writer = Some(tx);
        for i in 0..(ARTIFACT_QUEUE_CAP as u64 + 3) {
            acc.last_write = None;
            acc.push(sample_us(100 + i));
        }
        assert_eq!(acc.jobs_dropped, 3);
        let queued: Vec<ArtifactJob> = rx.try_iter().collect();
        assert_eq!(queued.len(), ARTIFACT_QUEUE_CAP);
        assert_eq!(queued[0].window.tick_count, 1);
    }

    #[test]
    fn writer_thread_produces_artifacts_and_final_flush_waits() {
        let dir = std::env::temp_dir().join(format!(
            "purgatory-tick-domains-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos())
        ));
        fs::create_dir_all(&dir).unwrap();
        let mut acc = TickDomainAccounting::with_artifact_dir(Some(dir.clone()));
        assert!(acc.artifacts_enabled());
        let mut refreshed = 0u32;
        for i in 1..=5u64 {
            acc.push_with(sample_us(i * 1000), |_| refreshed += 1);
        }
        assert_eq!(refreshed, 1, "snapshots refresh only on the writing tick");
        acc.force_write();
        for name in [
            "tick_domains.json",
            "tick_total_run.json",
            "capacity_live.json",
            "process_resources.json",
            "replication_fanout.json",
            "gameplay_workload.json",
            "tick_domains.ndjson",
        ] {
            assert!(dir.join(name).is_file(), "{name} missing after final flush");
        }
        let domains: TickDomainSnapshot =
            serde_json::from_slice(&fs::read(dir.join("tick_domains.json")).unwrap()).unwrap();
        assert_eq!(domains.tick_count, 5);
        let run: serde_json::Value =
            serde_json::from_slice(&fs::read(dir.join("tick_total_run.json")).unwrap()).unwrap();
        assert_eq!(run["sample_count"], 5);
        assert_eq!(run["max_ms"], 5.0);
        drop(acc);
        let _ = fs::remove_dir_all(&dir);
    }
}

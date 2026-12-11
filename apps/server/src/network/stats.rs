//! Server-side connection and load counters. Fixed-size atomics only.

use std::sync::atomic::{AtomicU64, Ordering};

use purgatory_protocol::DisconnectReasonCode;

#[derive(Debug, Default)]
pub struct ServerNetStats {
    pub active_handshakes: AtomicU64,
    pub total_accepted: AtomicU64,
    pub total_rejected: AtomicU64,
    pub version_mismatch: AtomicU64,
    pub malformed: AtomicU64,
    pub handshake_timeout: AtomicU64,
    pub unexpected: AtomicU64,
    pub clean_disconnect: AtomicU64,
    pub transport_loss: AtomicU64,
    pub rejected_oversized: AtomicU64,
    pub admission_refused: AtomicU64,
    /// QUIC Retry packets sent to unvalidated addresses (ADR-0080).
    pub address_retries: AtomicU64,
    /// Hellos refused for a bad, expired, replayed or revoked session token,
    /// or a development login in a build without them (ADR-0079).
    pub unauthenticated: AtomicU64,
    /// Accepted pre-game sessions closed for not entering in time (ADR-0080).
    pub pre_game_timeouts: AtomicU64,
    pub rate_limited: AtomicU64,
    /// `Dev*` control messages refused because this build or config does not
    /// allow player dev commands (Phase 0, B8).
    pub dev_commands_refused: AtomicU64,
    pub max_inflight: AtomicU64,
    pub max_handshakes: AtomicU64,
    pub session_created: AtomicU64,
    pub session_destroyed: AtomicU64,
    pub player_entity_spawned: AtomicU64,
    pub player_entity_despawned: AtomicU64,
    pub duplicate_session_detected: AtomicU64,
    pub lifecycle_handoff_dropped: AtomicU64,
    pub input_received: AtomicU64,
    pub input_accepted: AtomicU64,
    pub input_duplicate: AtomicU64,
    pub input_stale: AtomicU64,
    pub input_queue_overflow: AtomicU64,
    pub input_invalid: AtomicU64,
    pub input_rate_limited: AtomicU64,
    /// Input updates that found their connection's mailbox full and waited
    /// in the connection task (Phase 1, review M6). Nothing is dropped.
    pub input_mailbox_stalls: AtomicU64,
    pub input_handoff_dropped: AtomicU64,
    /// Results the client waits for (pickup, inventory, equipment, ability,
    /// interact, dialogue) dropped because the owner-to-client interact
    /// channel was full. Each one is a lost answer.
    pub interact_results_dropped: AtomicU64,
    /// Presentation one-shots dropped by their per-connection budget. These
    /// are cosmetic and lossy by design; kept apart so they cannot hide a
    /// real `interact_results_dropped`.
    pub oneshots_dropped: AtomicU64,
    /// Deepest input queue (shared queue or any one connection's mailbox) at
    /// the start of the owner's last drain.
    pub input_queue_current: AtomicU64,
    /// Highest `input_queue_current` seen. A connection mailbox holds at most
    /// `CONNECTION_INPUT_MAILBOX_CAP` (64); the shared queue `input_cap`.
    pub input_queue_max: AtomicU64,
    pub session_queue_max: AtomicU64,
    pub snapshots_built: AtomicU64,
    pub snapshot_build_count: AtomicU64,
    pub snapshot_sequence: AtomicU64,
    pub last_snapshot_entities: AtomicU64,
    pub snapshot_send_failed: AtomicU64,
    pub snapshot_encode_failed: AtomicU64,
    pub snapshots_sent: AtomicU64,
    pub bytes_in: AtomicU64,
    pub bytes_out: AtomicU64,
    pub active_player_entities: AtomicU64,
    pub peak_player_entities: AtomicU64,
    pub tick_count: AtomicU64,
    pub tick_overrun_count: AtomicU64,
    pub catch_up_ticks: AtomicU64,
    pub discarded_ns: AtomicU64,
    /// Scaled by 1000 for fixed-point ms storage in atomics.
    pub tick_work_mean_micros: AtomicU64,
    pub tick_work_p50_micros: AtomicU64,
    pub tick_work_p95_micros: AtomicU64,
    pub tick_work_p99_micros: AtomicU64,
    pub tick_work_max_micros: AtomicU64,
    pub scheduler_lateness_p95_micros: AtomicU64,
    pub scheduler_lateness_max_micros: AtomicU64,
    pub snapshot_build_time_max_micros: AtomicU64,
    pub snapshot_encode_time_max_micros: AtomicU64,
    pub snapshot_size_max_bytes: AtomicU64,
    pub memory_working_set_bytes: AtomicU64,
    pub memory_working_set_peak_bytes: AtomicU64,
    pub metrics_malformed_requests: AtomicU64,
    pub metrics_encode_failed: AtomicU64,
    pub admission_cap: AtomicU64,
    pub aoi_enters: AtomicU64,
    pub aoi_leaves: AtomicU64,
    pub aoi_updates: AtomicU64,
    pub aoi_churn_reentry: AtomicU64,
    pub aoi_update_bytes: AtomicU64,
    pub oldest_pending_ticks: AtomicU64,
    pub max_deferred_ticks: AtomicU64,
    pub replication_queue_depth_max: AtomicU64,
    pub scheduler_queued: AtomicU64,
    pub scheduler_due_critical: AtomicU64,
    pub scheduler_due_deferred: AtomicU64,
    pub scheduler_critical_ceiling_hits: AtomicU64,
    pub scheduler_deferred_exhausted: AtomicU64,
    pub actions_active: AtomicU64,
    pub events_produced: AtomicU64,
    pub events_processed: AtomicU64,
    pub spawn_queue_depth: AtomicU64,
    pub cadence_due: AtomicU64,
    pub command_rejects_gate: AtomicU64,
    pub command_rejects_other: AtomicU64,
    pub domain_rev_advances: AtomicU64,
    pub observer_pending_updates: AtomicU64,
    pub observer_pending_enters: AtomicU64,
    pub cadence_deferred_updates: AtomicU64,
    pub scheduler_scheduled_total: AtomicU64,
    pub scheduler_cancelled_total: AtomicU64,
    pub scheduler_critical_executed_total: AtomicU64,
    pub scheduler_deferred_executed_total: AtomicU64,
    pub actions_started_total: AtomicU64,
    pub actions_completed_total: AtomicU64,
    pub effects_applied_total: AtomicU64,
    pub effects_expired_total: AtomicU64,
    pub spawn_requests_total: AtomicU64,
    pub spawns_completed_total: AtomicU64,
    pub despawns_completed_total: AtomicU64,
    pub cadence_executions_total: AtomicU64,
    pub entities_spawned_total: AtomicU64,
}

impl ServerNetStats {
    /// Enters a handshake and updates the concurrency high-water mark.
    pub fn enter_handshake(&self) {
        let now = self
            .active_handshakes
            .fetch_add(1, Ordering::Relaxed)
            .saturating_add(1);
        self.max_handshakes.fetch_max(now, Ordering::Relaxed);
    }

    pub fn leave_handshake(&self) {
        self.active_handshakes.fetch_sub(1, Ordering::Relaxed);
    }

    pub fn note_reject(&self, code: DisconnectReasonCode) {
        self.total_rejected.fetch_add(1, Ordering::Relaxed);
        match code {
            DisconnectReasonCode::VersionMismatch => {
                self.version_mismatch.fetch_add(1, Ordering::Relaxed);
            }
            DisconnectReasonCode::Malformed => {
                self.malformed.fetch_add(1, Ordering::Relaxed);
            }
            DisconnectReasonCode::HandshakeTimeout => {
                self.handshake_timeout.fetch_add(1, Ordering::Relaxed);
            }
            DisconnectReasonCode::UnexpectedMessage => {
                self.unexpected.fetch_add(1, Ordering::Relaxed);
            }
            DisconnectReasonCode::Unauthenticated => {
                self.unauthenticated.fetch_add(1, Ordering::Relaxed);
            }
            DisconnectReasonCode::ServerShutdown
            | DisconnectReasonCode::PreGameTimeout
            | DisconnectReasonCode::TransferFailed => {}
            DisconnectReasonCode::AlreadyConnected | DisconnectReasonCode::UnknownUser => {}
        }
    }

    /// Active gauges (`sessions`, `inflight`, `handshakes`) return to baseline
    /// after churn. Every other field is cumulative and only grows.
    pub fn summary(&self, active_sessions: usize, inflight: u64, peak_sessions: usize) -> String {
        format!(
            "sessions={active_sessions} entities={} inflight={inflight} handshakes={} accepted={} rejected={} mismatch={} malformed={} oversized={} hs_timeout={} unexpected={} admission_refused={} rate_limited={} clean_dc={} transport_loss={} max_sessions={peak_sessions} max_inflight={} max_handshakes={} input_rx={} input_ok={} input_dup={} input_stale={} input_ovf={} input_bad={} input_rl={} input_drop={} life_drop={} snap_built={} snap_build_n={} snap_seq={} snap_ents={} snap_fail={} snap_enc_fail={} snap_sent={} bytes_in={} bytes_out={} tick={} overrun={} admission_cap={} input_stall={} interact_drop={} oneshot_drop={}",
            self.active_player_entities.load(Ordering::Relaxed),
            self.active_handshakes.load(Ordering::Relaxed),
            self.total_accepted.load(Ordering::Relaxed),
            self.total_rejected.load(Ordering::Relaxed),
            self.version_mismatch.load(Ordering::Relaxed),
            self.malformed.load(Ordering::Relaxed),
            self.rejected_oversized.load(Ordering::Relaxed),
            self.handshake_timeout.load(Ordering::Relaxed),
            self.unexpected.load(Ordering::Relaxed),
            self.admission_refused.load(Ordering::Relaxed),
            self.rate_limited.load(Ordering::Relaxed),
            self.clean_disconnect.load(Ordering::Relaxed),
            self.transport_loss.load(Ordering::Relaxed),
            self.max_inflight.load(Ordering::Relaxed),
            self.max_handshakes.load(Ordering::Relaxed),
            self.input_received.load(Ordering::Relaxed),
            self.input_accepted.load(Ordering::Relaxed),
            self.input_duplicate.load(Ordering::Relaxed),
            self.input_stale.load(Ordering::Relaxed),
            self.input_queue_overflow.load(Ordering::Relaxed),
            self.input_invalid.load(Ordering::Relaxed),
            self.input_rate_limited.load(Ordering::Relaxed),
            self.input_handoff_dropped.load(Ordering::Relaxed),
            self.lifecycle_handoff_dropped.load(Ordering::Relaxed),
            self.snapshots_built.load(Ordering::Relaxed),
            self.snapshot_build_count.load(Ordering::Relaxed),
            self.snapshot_sequence.load(Ordering::Relaxed),
            self.last_snapshot_entities.load(Ordering::Relaxed),
            self.snapshot_send_failed.load(Ordering::Relaxed),
            self.snapshot_encode_failed.load(Ordering::Relaxed),
            self.snapshots_sent.load(Ordering::Relaxed),
            self.bytes_in.load(Ordering::Relaxed),
            self.bytes_out.load(Ordering::Relaxed),
            self.tick_count.load(Ordering::Relaxed),
            self.tick_overrun_count.load(Ordering::Relaxed),
            self.admission_cap.load(Ordering::Relaxed),
            self.input_mailbox_stalls.load(Ordering::Relaxed),
            self.interact_results_dropped.load(Ordering::Relaxed),
            self.oneshots_dropped.load(Ordering::Relaxed),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handshake_gauge_returns_to_zero_and_keeps_peak() {
        let stats = ServerNetStats::default();
        stats.enter_handshake();
        stats.enter_handshake();
        assert_eq!(stats.active_handshakes.load(Ordering::Relaxed), 2);
        stats.leave_handshake();
        stats.leave_handshake();
        assert_eq!(stats.active_handshakes.load(Ordering::Relaxed), 0);
        assert_eq!(stats.max_handshakes.load(Ordering::Relaxed), 2);
        stats.enter_handshake();
        stats.leave_handshake();
        assert_eq!(stats.max_handshakes.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn summary_reports_gauges_and_peaks() {
        let stats = ServerNetStats::default();
        stats.enter_handshake();
        let line = stats.summary(1, 2, 3);
        assert!(line.contains("sessions=1"));
        assert!(line.contains("inflight=2"));
        assert!(line.contains("max_sessions=3"));
        assert!(line.contains("max_handshakes=1"));
        stats
            .interact_results_dropped
            .fetch_add(3, Ordering::Relaxed);
        stats.oneshots_dropped.fetch_add(7, Ordering::Relaxed);
        let line = stats.summary(1, 2, 3);
        assert!(line.contains("interact_drop=3"));
        assert!(line.contains("oneshot_drop=7"));
    }
}

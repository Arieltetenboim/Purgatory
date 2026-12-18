# Performance budgets

Living budgets. Values may be `TBD` until a phase produces measurements.

The 30 Hz / ~33.33 ms figures below are **tick spacing**, not permission for simulation code to consume 33 ms of CPU.

| Metric | Budget | Current | Notes |
|---|---|---|---|
| Server simulation tick rate | 30 Hz | 30 Hz configured | Initial engineering value, not a permanent promise. Constant: `TICK_RATE_HZ`. |
| Wall interval per simulation tick | ≈ 33.33 ms | 33_333_333 ns | `1_000_000_000 / 30` ns. Spacing between ticks, not a CPU allowance. |
| CPU time per simulation tick | TBD | schema-3 `tick_work_*` + 6G.2 / 7.1–7.5 domain artifacts | Profile p50/p95/p99 before setting. Must stay well below the 33.33 ms wall interval. Domain breakdown is file artifacts, not additional UDP fields. Observation (localhost, idle@256 Release): 6G.2 tick p99 ≈ 16 ms / AOI ≈ 13 ms; after 6G.3 steady-interest skip ≈ 8.0 / 5.8 ms; after 6G.7C hotspot selective @256 tick p99 ≈ 4.8 ms. 7.2 smoke (representative-mixed@8): tick p99 ≈ 0.51 ms, dominant `npc_activity`. **7.5:** mixed@128 util ~8–11%, dominant `replication_policy`; dense@64 util ~10%; unattributed residual ~15–25% (timer noise after Instant span close) — **not** budgets. See [`PHASE_75_REPORT.md`](https://github.com/Arieltetenboim/Purgatory/blob/d7ec48796fd62ec8623443918402b37eae458fe7/docs/PHASE_75_REPORT.md). |
| Capacity artifact windows | last 120 ticks | `TICK_DOMAIN_WINDOW_SAMPLES` | `*_ms` percentiles in `tick_domains.json` and `tick_p99_ms` in `capacity_live.json` cover only the last 120 ticks (~4 s at 30 Hz). Nearest-rank "p99" over 120 samples is the second-highest sample, a near-max of recent ticks, not a run-long p99; the run-long distribution is `tick_histogram.json` (row below). Artifacts are written about once per second by a background thread (`purgatory-artifacts`); a full writer queue drops the batch and counts it (`artifact_batches_dropped`), and the tick never blocks. The interest-locality, replication-fanout and workload snapshots are built only on the tick that hands a batch to the writer. |
| Process CPU utilization | TBD | 6G.2 / 7.1 `process_resources.json` + `capacity_live.json` | `cpu_utilization_pct` is raw (**100 = one logical core busy**). `cpu_normalized_per_logical_pct` is machine-relative (**100 = all logical cores busy**). Observation: ladder cells often 0–80% of one core on a 20-logical machine. |
| Max catch-up elapsed time per outer update | 1 s | 1 s | Surplus elapsed time is discarded. See ADR-0011. |
| Client FPS | TBD | independent of 30 Hz sim | Observed on this machine: render frames >> simulation ticks |
| Client frame time | ≤ 16.7 ms p99 (60 Hz), with 100 remote players in view | **unmeasured** | First client budget (MMO overhaul Phase 1, B10). Covers CPU work per rendered frame on the reference desktop: input, prediction, interpolation, presentation, UI, draw submission. Not yet instrumented, and no phase of the overhaul plan schedules the measurement yet; revise it once measured. 100 matches the default known-set cap (64) plus NPCs and headroom. |
| Horizontal max ground / air speed | 6 world units / s | `FootnoteConfig::max_ground_speed` / `max_air_speed` | Integrated as accel toward target, not snap-to-speed |
| Ground acceleration | 40 world units / s² | `ground_acceleration` | Several ticks to reach max from rest |
| Ground deceleration | 50 world units / s² | `ground_deceleration` | Idle friction on ground only |
| Air acceleration | 20 world units / s² | `air_acceleration` | Air idle does not kill horizontal velocity |
| Gravity | 36 world units / s² | `FootnoteConfig::gravity` | `+Y` up; gravity decreases `velocity.y` |
| Jump velocity | 11 world units / s | `FootnoteConfig::jump_velocity` | Instantaneous; grounded only; preserves `vx` |
| Player FOOTNOTE tick allocations | 0 heap after warm-up | per-address platform list + reused `World::platform_scratch` | Phase 1 (M2, #12): no per-tick slot scan and no platform cap; the reused buffer only grows. Replaces the stack `PlatformScratch` (cap 64), which silently dropped extra platforms. NPC physics uses the same list. |
| Contact epsilon | 0.001 wu | `CONTACT_EPSILON` | Touch ≠ penetrate; ceiling snap separates by epsilon |
| Max Solid recovery translation | 0.5 wu | `MAX_RECOVERY_TRANSLATION` | Exceptional path only |
| Collision history (client debug) | 16 events | ring buffer | Presentation-only; detector OFF by default |
| Client parallax layers | 3 primitive layers | far 0.15 / mid 0.40 / near 0.70 | Presentation-only; batched into existing quad upload |
| Debug time scale | 1.0 / 0.5 / 0.25 | wall elapsed × scale → clock | Does not change `TICK_RATE_HZ` |
| Bytes/sec/player | TBD | 7.4 mixed@64 ~3.5 KiB/s/client; mixed@128 ~4.3; dense@32 ~8.4 (app outbound) | Localhost Release selective/high; see [`PHASE_74_REPORT.md`](https://github.com/Arieltetenboim/Purgatory/blob/d7ec48796fd62ec8623443918402b37eae458fe7/docs/PHASE_74_REPORT.md). Not a capacity claim |
| Snapshot entity decode bound | 256 | `MAX_ENTITIES_PER_SNAPSHOT` | Mechanical bound; byte cap still 8192. Replication frames are also capped at 256 records when published (`encode_replication_frame` rejects more, which would commit nothing and rebuild the same frame every tick). |
| Replication frame soft budget | 4096 bytes default | `REPLICATION_FRAME_BUDGET_BYTES` / env override | Pre-commit encoded size; wall 8192. The fixed 8-byte `aoi_debug` trailer that every shipped frame carries counts against the budget. The env var `PURGATORY_REPLICATION_FRAME_BUDGET_BYTES` (clamped to 512–8192) is read once per process and cached, as is `PURGATORY_REPLICATION_STRANGER_CADENCE_MULT` (clamped to 1–8); changing either needs a server restart. 7.4: binds near ≤1024 on mixed@64; default 4096 unbound. |
| Writer queue cap | 4 frames | `WRITER_QUEUE_CAP` | If full, intent stays pending; no encode-and-drop. 7.4 envelope: depth max 1, push fails 0 (localhost). |
| Spatial grid cell size | 4.0 wu | `SPATIAL_CELL_SIZE_WU` | Initial tunable, not an architectural invariant (ADR-0038) |
| AOI enter | view envelope + 2 wu prefetch | `AOI_PREFETCH_MARGIN` | Server-derived from observer pose, FOOTNOTE viewport, Dead Zone, camera clamp. Not client-authored camera. |
| AOI leave margin | +2 wu beyond enter | `AOI_LEAVE_MARGIN` | Hysteresis band; ObserverReplicationState still owns Known/WantLeave |
| AOI known-set cap | 64 entities per observer (excluding itself) | `AOI_KNOWN_CAP_DEFAULT`, env `PURGATORY_AOI_KNOWN_CAP` (8..=192) | Phase 1, ADR-0077. Ranked: party/target, then in view NPCs/interactables, players, items, then the prefetch band. 2 wu credit for Known entities. Bounds per-subject fan-out, so replication grows with population × cap, not population². |
| Known-set re-rank interval | 15 ticks (0.5 s), saturated observers only | `KNOWN_SET_RERANK_INTERVAL` | Staggered by observer index. Needed because motion on a map that the AOI rects cover dirties no observer. |
| Per-connection input mailbox | 64 updates | `CONNECTION_INPUT_MAILBOX_CAP` | Phase 1 (M6). Drained every tick. Full mailbox: the update waits in the connection task and its control reader pauses; replication writes continue. Counted in `input_mailbox_stalls`. |
| Snapshot build cost | local interest | 6D A/B N=50: tick mean ~0.95 ms, p99 ~6 ms; C N=50 mean 0.62 ms | `publish_observer_frame` peak ~4 ms. Localhost mixed 45 s. Not capacity. [`PHASE_6D_PERFORMANCE.md`](PHASE_6D_PERFORMANCE.md) |
| Remote interp delay | 3 ticks (~100 ms) | `INTERPOLATION_DELAY_TICKS` | Client presentation only; uses `TICK_DURATION` |
| Remote interp history | 16 samples | `INTERPOLATION_HISTORY_CAP` | Bounded; ~0.5 s at 30 Hz |
| Interp teleport snap | 8 wu | `INTERPOLATION_SNAP_DISTANCE` | Presentation tuning, not gameplay |
| Local prediction | 1 player | `LocalPrediction` + client `World` | No full World clone; no remote prediction |
| Prediction re-anchor | 8 wu | `PREDICTION_REANCHOR_DISTANCE` | Hard snap only; no soft reconciliation |
| Prediction catch-up | ≤ `MAX_CATCH_UP_TICKS` | shared `SimulationClock` | Same bound as sim clock; no unlimited loop |
| Connected players | TBD | ≥2 network sessions; load harness up to admission | Remotes interpolated; local predicted; load mode admission ≤256 |
| Tick work overrun | server work > 33.333 ms | recorded; not auto-WARN | Phase 5.7: one overrun ≠ classification WARN; sustained server pressure may WARN |
| Tick time percentiles | whole-run histogram | `tick_histogram.json` / `.ndjson` | Phase 1 (B10, M5). Log-linear buckets, at most 1/64 above the true value. Replaces the window "p99", which over 120 samples is the second-largest tick of about 4 s. `tools/tick_histogram_window.py` gives any span. Artifact files are written by the `purgatory-artifacts` thread, not the tick thread. |
| Bot scheduler cadence | harness wall clock | `bot_scheduler_*_ms` in metrics.csv | Not server sim cost; not a WARN by itself |
| Load metrics export | localhost UDP | `127.0.0.1:5002` | Off-protocol `LoadMetricsV1` **schema 3** (`PURGSTAT`); missed poll ≠ zeros; rates from counter deltas. Domain timings stay run artifacts, not datagram fields. Do not bump the metrics schema from this document. |
| Soak duration | configurable | Mixed preset default 30 min | Evidence run length, not a permanent quality threshold or the only soak definition |
| Scheduler live slots | 4096 | `SCHEDULER_CAPACITY` | Rejects new work rather than growing unbounded |
| Critical scheduler drain ceiling | 1024 / tick | `CRITICAL_DRAIN_CEILING` | Pathological-overload safeguard; remainder carries forward; not a gameplay budget |
| Deferred scheduler drain | 32 / tick (min 1) | `DEFERRED_DRAIN_BUDGET` | FIFO progress guarantee; `ceil(N/B)` ticks to drain N due jobs |
| Handshake timeout | 5 s | `HANDSHAKE_TIMEOUT` | Hello/Welcome incomplete; not idle timeout |
| Idle timeout | 15 s | `IDLE_TIMEOUT` | Explicit Quinn `max_idle_timeout`; transport liveness, not AFK |
| Pre-game timeout | 180 s | `PRE_GAME_TIMEOUT` / `NetworkAbuseConfig::pre_game_timeout` | A connection that has not entered a character 180 s after `FrontendSessionReady` is closed with `PreGameTimeout` (ADR-0080). Not reset by control messages. Not an anti-flood measure: the control-message rate limit below is, and it also applies to Enter/Create on a readiness-probe session. |
| Control message max | 4096 bytes | `MAX_CONTROL_MESSAGE_BYTES` | Length prefix checked before alloc |
| Datagram payload max | 256 bytes | `MAX_DATAGRAM_BYTES` | Ping/pong only in Phase 5.0 |
| Ping cadence | 1 s | `PING_INTERVAL` | Datagram nonce only; not a gameplay timer |
| Outstanding ping nonces | 4 | drop oldest | Lost Pongs cannot grow a map |
| Concurrent handshake/session tasks | 32 | `NetworkAbuseConfig::max_inflight_connection_tasks` | Admission/concurrency safety, **not** MMO player capacity. Excess `Incoming` refused |
| Max concurrent bidi streams | 1 | abuse policy | Control stream only; extra streams refused by transport |
| Malformed complete-control budget | 32 | per connection | Then disconnect that peer |
| Invalid datagram budget | 16 | per connection | Then disconnect that peer |
| Control messages / window | 8 / 1 s | server `Instant` | 16 rate-drops then disconnect |
| Network diagnostic history | 48 events | `NETWORK_HISTORY_CAP` | Lifecycle/failure ring; no RTT rows |
| Client command queue | 8 | `CMD_CAP` (Connect only) | Disconnect/Shutdown use the watch control plane, never this queue |
| Client lifecycle queue | 16 | `LIFECYCLE_CAP` | Reliable; telemetry saturation cannot hide a disconnect |
| Client telemetry queue | 32 | `TELEMETRY_CAP` | Droppable; drops are counted |
| Peak sessions under soak | 10 | `SessionTable::high_water`, 10×100 extended soak | Localhost convergence check, **not** a player-capacity claim |
| Peak inflight tasks under soak | 10 | `max_inflight` ≤ admission cap | Debug, Windows MSVC, 2026-08-27: 1000 sequential cycles ≈ 31 s, 10×100 multi-client ≈ 6 s, 8-seed × 120-op chaos ≈ 3.5 s. Do not optimize from Debug timing |
| Active entities | TBD | 1,000 / 10,000 lifecycle tests | Debug, Windows MSVC, 2026-08-26: 1,000 tiny platforms spawn ≈ 86 µs, iterate ≈ 27 µs, despawn ≈ 58 µs. Not a player-count claim. Do not optimize from Debug timing. |
| Memory | TBD | TBD | Server and client reported separately |
| CPU | TBD | TBD | Include machine spec with every measurement |
| Equipment full state (all empty) | 1 byte | `EQUIPMENT_FULL_EMPTY_BYTES` | Occupied-mask only; measurement codec, not protocol v11 |
| Equipment one-slot equip delta | 10 bytes | `EQUIPMENT_DELTA_EQUIP_BYTES` | Changed-mask + presence + `ContentId` token |
| Equipment one-slot unequip delta | 2 bytes | `EQUIPMENT_DELTA_UNEQUIP_BYTES` | Changed-mask + presence `0` |

## Recording rules

- Write measurements when a phase affects scale.
- Include machine specification, build mode, scenario, and observed bottleneck.
- Do not claim MMO scale from an unmeasured prototype.
- Database latency must not stall the simulation tick. A 12A command-latency sample was not collected: the local PostgreSQL 18 service was running, but `PURGATORY_TEST_DATABASE_URL` was unset and a non-interactive login to that service waits for a password. Do not infer production capacity from a later local sample. 12B admission on GitHub Actions run 36616722639, commit `3cba39d`, printed `12B_LIFECYCLE admit_us=7004` from `one_user_has_one_live_character_across_connections`. The same run's command workload was `total_ms=555`, `mean_us=6176` for 90 commits. Run 36610664941 printed `admit_us=7165`, `total_ms=549`, `mean_us=6103`. The earlier run 36605649710 printed `admit_us=5544`, `total_ms=409`, `mean_us=4552`. All of these are debug-profile measurements on the GitHub runner, not capacity claims. Phase 12 C6 on the local Windows host (`ENA`, i7-13650HX, disposable Docker PostgreSQL 18 on `127.0.0.1:5433`, debug `cargo test`) measured durable p50 ≈ 24–41 ms and `simulate_tick` p99 ≤ 0.49 ms through 32 characters while save-queue pressure coalesced and acknowledged keys replayed cleanly; see [`PHASE_12_C6_MEASURED_LOAD.md`](PHASE_12_C6_MEASURED_LOAD.md). Not a capacity claim.
- Do not treat the tick interval as a CPU budget.

The previously observed load-only stall around 128 clients is **not** an established server bottleneck and is **not** a budget. 6G.2 did not reproduce a server-domain hang; 6G.7B/C showed replication remaining cheap at 128 and healthy server-side ticks at 256 under the validated workload. Higher-load saturation/timeouts are unattributed (simulation/tick vs server transport vs harness/client). Client `pending_window_stall_ticks` counts skipped predicted ticks when the 128-command pending window is full. Do not raise `PREDICTION_PENDING_CAP` from this document. Do not invent player-capacity or tick p95/p99 targets here.

## Phase 7.4 network observations (not SLA)

- Outbound path ownership in `network_pressure.json` schema 2 (`frames_*` / `bytes_*` / `write_calls`). `write_drain` is drain latency, not QUIC CPU.
- Peak outbound in tested envelope ≈ 0.53 MB/s (mixed@128). Transport cliff **beyond** mixed@128 / dense@64 on this host.
- See [`PHASE_74_REPORT.md`](https://github.com/Arieltetenboim/Purgatory/blob/d7ec48796fd62ec8623443918402b37eae458fe7/docs/PHASE_74_REPORT.md).

## Phase 7.5 CPU ownership observations (not SLA)

- Instant span close: post-push commit + outer publish glue attributed to existing leaves; unattributed share ~30–39% → ~15–25%.
- Growth owner: `replication_policy` (observer × pending). Peak tick util ≲11% through mixed@128 / dense@64. Parallelism **not** justified.
- See [`PHASE_75_REPORT.md`](https://github.com/Arieltetenboim/Purgatory/blob/d7ec48796fd62ec8623443918402b37eae458fe7/docs/PHASE_75_REPORT.md).

## Phase 7.6 capacity model (measured vs modeled)

- **Measured:** 7.5 ladder/canonical envelopes; falsify cells mixed@48, mixed@16+npc96, mixed@32 a4/p6, dense@48.
- **Modeled (not SLA):** `policy_ms ≈ 0.044 + 3.26e-4·scanned/tick`; `npc_ms ≈ -0.040 + 9.0e-3·npc_updates/tick`; tick holdout MAPE ~22%.
- **Sensitivity:** +10% players ≈ +6.7% tick at mixed@64 shape (fastest headroom consumer).
- **Memory model:** `rss_mb ≈ 9.54 + 0.096·P + 0.015·NPC` (calib MAPE ~1.6%).
- No production player cap. Far util≈50% extrapolations are unsupported.
- See [`PHASE_76_REPORT.md`](https://github.com/Arieltetenboim/Purgatory/blob/d7ec48796fd62ec8623443918402b37eae458fe7/docs/PHASE_76_REPORT.md).

## Phase 7.7 scaling architecture (decision; not SLA)

- **Canonical:** single process / single `World` owner (ADR-0056). No parallelism/sharding implemented.
- Likely first future limiter: `replication_policy`. Preferred first horizontal unit: channels/instances.
- Scaling triggers and readiness backlog: [`PHASE_77_REPORT.md`](https://github.com/Arieltetenboim/Purgatory/blob/d7ec48796fd62ec8623443918402b37eae458fe7/docs/PHASE_77_REPORT.md).

## Phase 7.8 production performance gate

- Entry: `./scripts/phase_78_gate.ps1` — thresholds in `scripts/phase_78_thresholds.json`.
- Frozen cells: mixed@8/64/128, dense@64, soak hotspot@32+NPC 8m; unit budget tests.
- Absolute tick/util caps preserve headroom vs 33.3 ms (not a player-capacity claim).
- Baseline: `logs/load/capacity_78/baseline/baseline.json`. Closed verdict **YELLOW** (harness WARN).
- See [`PHASE_78_REPORT.md`](PHASE_78_REPORT.md). **Phase 7 complete.**

## Phase 8C equipment wire sizes (measured codec; not compact ContentId mapping)

Control envelopes include the 1-byte tag:

| Payload | Bytes with tag |
|---|---:|
| EquipRequest | 14 (`seq` u32 + slot u8 + ContentId u64) |
| UnequipRequest | 6 |
| Equipment Accepted | 5 |
| Equipment Rejected | 6 |

Full equipment domain (occupied-mask + tokens; no Enter presence byte):

| State | Bytes |
|---|---:|
| All empty | 1 |
| One slot occupied | 9 |
| Six slots occupied | 49 |

One-slot deltas: equip **10**, unequip **2**. ContentId (8 bytes) dominates occupied payloads; compact mapping is deferred. Stable equipment after convergence emits **zero** equipment Update records until the next mutation. See [`PHASE_8C_REPORT.md`](https://github.com/Arieltetenboim/Purgatory/blob/d7ec48796fd62ec8623443918402b37eae458fe7/docs/PHASE_8C_REPORT.md).

## Phase 8D presentation bridge cost (not a capacity claim)

Per visible player: Humanoid v0 `copy_bind` + `evaluate` O(16). Pose buffers allocated on AOI enter and reused. `BoneTarget` → `BoneIndex` is bound once per `CharacterPresentationSet`, not per frame. Sync copies a small `Vec` of Copy presentation states. Local S2 debug evaluate is still separate this slice. See [`PHASE_8D_REPORT.md`](https://github.com/Arieltetenboim/Purgatory/blob/d7ec48796fd62ec8623443918402b37eae458fe7/docs/PHASE_8D_REPORT.md).

## Phase 13 character presentation CPU (not GPU acceptance)

Release measurement of the production presentation path, 200 simulated characters, 182 visible, 5 geometry batches, 2166 planned draw calls. CPU preparation p50 about 11.7 ms and p99 about 12.2 ms. No GPU submission was timed. Draw calls stay high because each equipment texture is its own run. A later pass should measure texture batching, texture arrays or atlases, reusable geometry, and native GPU time. This is not a renderer redesign and not a frame-time acceptance.

# Phase 12 C6: Measured persistence load

Status: measurement recorded for the existing PostgreSQL writer and GameplayOwner path. Production behavior is unchanged aside from a focused ignored measurement test. Phase 12 remains open. Root `PHASE` stays `12.12C`. These results are not a production capacity claim.

Baseline: `phase12/c5-backup-restore` at `29e93fc4293fdd323a1f22f1b1ac840e7fc47d92`.
Branch: `phase12/c6-measured-persistence-load`.
Database: disposable `postgres:18` container `purgatory-12c-c6`, database `purgatory_12a_test` on `127.0.0.1:5433`. Disposable `p12a_*` schemas created per ladder step. `Purgatory_dev` was not used.

## Hardware and configuration

| Item | Value |
|---|---|
| Host | `ENA` |
| CPU | 13th Gen Intel Core i7-13650HX |
| Logical processors | 20 |
| Physical memory | 16 873 545 728 bytes (~15.7 GiB) |
| OS | Windows 11 Home 10.0.26300 |
| Build | `cargo test` debug profile (`test` / unoptimized + debuginfo) |
| PostgreSQL | 18.6 in Docker (`postgres:18`) |
| Port | `127.0.0.1:5433` |
| `fsync` | `on` |
| `synchronous_commit` | `on` |
| `full_page_writes` | `on` |
| `wal_level` | `replica` |
| `archive_mode` | `off` |
| `max_connections` | 100 |
| Persist worker queue | 64 commands (`PersistenceHandle`) |

## Workload

Ignored test `postgres_12c_c6_measured_persistence_load` reuses the existing 12C disposable PostgreSQL harness, `GameplayOwner`, and `PersistenceHandle` diagnostics. For each ladder step `N ∈ {1, 8, 32}`:

1. Create `N` characters with practice swords.
2. Run 12 equip/unequip durable cycles per character, settling each acknowledged command through the leased commit path.
3. After each cycle, change HP and `simulate_tick` so health snapshots enqueue on the persistence worker; wait until each snapshot is adopted before the next durable command.
4. At mid-load, reconnect half of the characters (logout snapshot + admit + `enter_restored`).
5. Burst 96 ticks of HP changes to pressure the bounded save queue.
6. Stop pressure, drain parked snapshots, and assert zero save failures.
7. Replay every acknowledged command key twice and confirm identical stored results with no minted items.
8. Confirm each weapon remains owned by its character in the expected inventory or equipped location.

Command:

```text
cargo test -p purgatory-server --bin purgatory-server postgres_12c_c6_measured_persistence_load -- --ignored --nocapture --test-threads=1
```

## Measured results

| Characters | Duration | Commands | Throughput | Durable p50 / p95 / p99 / max (µs) | Tick p50 / p95 / p99 / max (µs) | enqueue_accepted | queue_full | deferred_latest | coalesced_replaced | save_failures | ack replayed |
|---|---|---|---|---|---|---|---|---|---|---|---|
| 1 | 995 ms | 12 | 12.06 /s | 40875 / 50619 / 50619 / 51193 | 135 / 196 / 231 / 324 | 64 | 0 | 0 | 0 | 0 | 12 |
| 8 | 5595 ms | 96 | 17.16 /s | 24160 / 52893 / 60720 / 73081 | 180 / 287 / 366 / 383 | 161 | 351 | 8 | 343 | 0 | 96 |
| 32 | 22103 ms | 384 | 17.37 /s | 24841 / 57270 / 73955 / 103370 | 339 / 454 / 486 / 552 | 449 | 1599 | 64 | 1535 | 0 | 384 |

Tick budget comparison: wall interval ≈ 33 333 µs. Observed tick p99 stayed ≤ 486 µs at 32 characters (about 1.5% of the interval). Durable command latency is worker/database time and is intentionally off the simulation clock.

Existing single-character 12A workload on the same disposable database:

```text
PURGATORY 12A workload: 90 commits, 30 place/ground/retire cycles, total_ms=2222, mean_us=24698, debug_or_current_profile, not a production capacity claim
```

## Acceptance checks

- Bounded queues: under the 8- and 32-character pressure bursts, `queue_full` increased and deferred latest-per-character coalescing absorbed the surplus (`deferred_latest` equaled the active character count; `coalesced_replaced` grew). The queue did not grow without bound.
- Recovery after pressure: after load stopped, parked snapshots drained, `save_failures=0`, and `worker_closed=0`.
- No observed loss or duplication of acknowledged durable operations: every recorded command key replayed twice with identical revisions and empty mint lists; final weapon ownership matched the last equip/unequip state for all characters.
- Simulation tick work stayed well below the 33.33 ms wall interval while durable commits and health snapshots ran.

## Comparison to performance budgets

| Budget / note | Observation |
|---|---|
| Wall interval ≈ 33.33 ms | Tick p99 ≪ interval at 1/8/32 in this harness |
| Database latency must not stall the simulation tick | Durable commits were measured separately; `simulate_tick` stayed sub-millisecond while the worker handled saves |
| Writer/persist queue is bounded with latest-per-character coalescing | Confirmed under forced save pressure at 8 and 32 characters |
| Prior 12B debug samples (`mean_us` ~4.5–17.7 ms on other hosts) | This host's debug durable p50 ≈ 24–41 ms; same class of debug measurement, not a capacity claim |

## Skipped checks

- Live `purgatory-server` + `purgatory-load` bots were not run. UDP `127.0.0.1:5001` and `5002` were already held by the existing development server process. Full-process PURGSTAT tick export under bot churn was therefore skipped.
- Release-profile timing was not collected.
- Normal-client visual/multiplayer observation was not part of this slice.
- C0–C5 suites were not repeated.
- No production optimization was attempted; no bottleneck repair was required from this evidence.

## Evidence limitations

- Measurements are localhost debug-profile timings against a disposable Docker PostgreSQL instance on the same Windows host.
- Tick samples are `GameplayOwner::simulate_tick` durations in the ignored harness, not a full outer-loop wake that also drains network channels.
- Durable latency includes synchronous leased commits on the test thread; the live server submits those commits on the persistence worker without awaiting them inside `simulate_tick`.
- Throughput and p99 values must not be treated as supported player capacity.

## Persistence impact

This slice adds an ignored measurement test and records disposable load evidence. It does not change authored content, durable schema, protocol, or the production writer path. No production defect was confirmed.

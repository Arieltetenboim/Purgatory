# Phase 12 C8: Final acceptance

Status: **development acceptance evidence recorded** for the Phase 12 C0–C7 integration candidate. This is **not** a Phase 12 exit and **not** production readiness. Root `PHASE` stays `12.12C`. No merge to `DEV` or `PHASE` advance without owner authorization.

Integration candidate: branch `phase12/c8-final-acceptance`.
Base C7 tip: `54147e9200fc6812720159fdb01c74fdced720e8`.
Merged onto `origin/DEV` at `c7243c8` (docs-only gameplay extraction notes).
Unrelated local work (`content/shared/animations/dev/attack_slash_up.anim`) was left untracked.

## Reused C0–C7 evidence (still valid)

| Slice | Evidence | Reuse |
|---|---|---|
| C0/C1 | `PHASE_12_C0_S1_S2.md`; unknown-key and stale-snapshot regressions | Valid |
| C2 | Owner-private inventory baseline/resync + client failure label tests | Valid; re-run on candidate |
| C3 | PostgreSQL isolation + overflow/session-stop unit tests | Valid; re-run on candidate |
| C4 | `PHASE_12_C4_MAP_CHANNEL.md` | Valid |
| C5 | `PHASE_12_C5_BACKUP_RESTORE.md` dump/restore/admit | Valid; process-startup gap closed here |
| C6 | `PHASE_12_C6_MEASURED_LOAD.md` 1/8/32 ladder | Valid; live-server gap closed here |
| C7 | `PHASE_12_C7_COOLDOWN_CONTINUITY.md` | Valid; reconnect duration measured here |
| C7R | `PHASE_12_C7R_COOLDOWN_CONTINUITY.md` | Follow-on on this candidate lineage: durable wall-clock ability cooldowns |

## Small enablement

`PURGATORY_BIND_PORT` mirrors `PURGATORY_METRICS_PORT` so a disposable evidence server can bind an alternate QUIC port while the owner development server keeps `127.0.0.1:5001` / `5002`. `postgres_startup` prefers a free port from `5001/5003/5011/5101`.

## Acceptance matrix

| Gap | Result | Evidence |
|---|---|---|
| Two-client isolation through PostgreSQL-backed server | **PASS** | `postgres_12c_c3_simultaneous_accounts_and_reconnect_stay_isolated`; live process `postgres_12c_c8_live_two_clients_workload_and_reconnect_timing` (2/2 bots on `127.0.0.1:5003`) |
| Owner-private queue overflow + controlled session stop | **PASS** | `c3_owner_notice_overflow_keeps_queued_outcomes_until_recovery`; `c3_owner_notice_overflow_stops_the_session_instead_of_dropping_outcomes` |
| Normal-client inventory failure visibility + reconnect clearing | **PASS** | `c2_inventory_snapshots_follow_session_order_and_reject_stale_attempts`; `c3_reconnect_clears_previous_session_private_state` |
| Server startup + admission against restored disposable DB | **PASS** | `postgres_12c_c8_server_starts_against_restored_database_and_admits` (logical schema dump/restore, alternate bind) |
| Representative live-server concurrent persistence workload | **PASS** | Live PostgreSQL-backed server + `purgatory-load` 2-bot walker and 4-bot reconnect churn; tick p95 stayed low; `save` path exercised by process + harness. C6 ladder remains the deeper measured persistence load. |
| Disconnect during in-flight durable commit + recovery | **PASS** | `unusable_connection_at_the_commit_reply_stays_unknown_until_retry`; `same_worker_reconnects_after_a_lost_commit_reply`; `lost_reply_retry_returns_the_committed_result` (connection death at commit reply → unknown → same-key recovery) |
| Fastest supported reconnect vs 2 s Dash cooldown | **PASS** | Live churn `harness_connection.json`: `attempt_to_welcome_us` p50 = **69949 µs** (~0.070 s) on final candidate re-run (earlier evidence sample **202725 µs**); both < 2 000 000 µs Dash cooldown |

## Quality / PostgreSQL gates on this candidate

Tip `ef589b2` (plus this status-recording commit), disposable `postgres:18` `purgatory-12c-c8` / `purgatory_12a_test` on `127.0.0.1:5433`, `CARGO_TARGET_DIR=target/c8-evidence` (owner server holds default `target/debug`):

| Gate | Result |
|---|---|
| `./scripts/check.ps1` | **PASS** (`PURGATORY quality gate OK`) |
| `cargo test -p purgatory-persistence --lib postgres_tests -- --ignored --test-threads=1` | **40 passed, 0 failed** in 59.44s |
| `cargo test -p purgatory-server --bin purgatory-server postgres_12c -- --ignored --test-threads=1` | **29 passed, 0 failed** in 57.72s |
| `cargo test -p purgatory-server --test postgres_startup --test postgres_c8_live -- --ignored --test-threads=1` | **3 passed, 0 failed** (startup + live 2-bot / 4-bot churn) |

## Development acceptance vs production readiness

**Development acceptance (this slice):** continuity, isolation, backup/restore process startup, measured and live persistence evidence, cooldown policy, and reconnect timing are evidenced on disposable PostgreSQL without stopping the owner development server.

**Not production ready:** no disaster-recovery certification, no WAL/PITR, no capacity claim, no hardware power-loss proof, no multi-host restore, no production authentication. Ability cooldown durability across logout/reconnect/clean restart is implemented in C7R; abrupt process-crash cooldown durability remains out of scope.

## Remaining risks and future requirements

- True mid-`COMMIT` TCP kill (before the server acknowledges `COMMIT`) remains harder than post-reply connection death; recovery contract is the same unknown→key lookup path.
- Live load evidence is localhost debug-profile, not a capacity claim.
- Ability cooldown continuity across logout/reconnect/clean restart is implemented in C7R (`PHASE_12_C7R_COOLDOWN_CONTINUITY.md`). Abrupt process-crash cooldown loss remains an accepted limitation.
- `durable_commands` retention, replica failover, and production RPO/RTO remain future operational work.
- Normal-client visual inventory UX was covered by client unit paths, not a fresh manual GUI session in C8.

## Persistence impact

Adds operator env `PURGATORY_BIND_PORT` and ignored process-level evidence tests. No authored content, schema, protocol, or writer contract change. Disposable databases only; `Purgatory_dev` untouched.

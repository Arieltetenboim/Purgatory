# Phase 12 Final Closeout (C9)

Status: **implementation candidate on `fix/phase12-final-closeout`**. This is
**not** a formal Phase 12 exit and does **not** advance root `PHASE`.

Baseline: `origin/DEV` at `cc111c2a405468dc6c294a191bab0814a34b6c5f`.
`VERSION` `12.1.23` → `12.1.24`. `PHASE` remains `12.12C`.

## Reviewed findings

| ID | Finding | Root cause | Repair |
|---|---|---|---|
| C9A | Pending handoffs only settled on shutdown | Worker used indefinite `blocking_recv` with no idle retry | Bounded idle/`KickPendingRetry` settlement via existing worker |
| C9B | Capacity errors discarded (`let _ =`) | Failed remember still continued; entity already unlinked | Preflight `remember_pending_handoff` before unlink; fenced replace; refuse without eviction |
| C9C | Multi-tx settlement unclear vs atomic | Cooldown → snapshot → release are separate txs | Confirmed **recoverable staged settlement**; boundary tests |
| C9D | Shutdown could hide unsettled work | `Drained` omitted pending count; channel release failure silent | Report `pending_handoffs_remaining` + `channel_release_failed` |
| C9E | Authority loss dropped recoverable state | `LogoutKind::Lost` unlinked with no handoff | Capture leased snapshot for same-process reclaim; no foreign write |

## Settlement transaction boundaries

Accepted model: **recoverable multi-transaction settlement with durable fencing**
(not a single atomic SQL transaction).

1. Before cooldown staging — continuity `live`; ordinary foreign admit blocked.
2. After cooldown / before snapshot — absolute deadlines durable; continuity still `live`.
3. After snapshot / before release — applied snapshot; continuity still unresolved.
4. After release — `continuity=settled`; lost ack recoverable by idempotent retry.
5. Lease expiry / stale generation / repeated request — fencing holds; no economic duplication.

Failed snapshots do not authorize lease release. Pending process-local handoff is
cleared only after confirmed durable outcome.

## Pending handoff recovery policy

- Process-local map on the existing persistence worker (no second subsystem).
- Retained independently of `EntityId`.
- Normal operation: `KickPendingRetry` + idle `try_recv` batch (`PENDING_RETRY_BATCH=4`) with exponential backoff (`100ms` … `5s`).
- Shutdown: settle all remaining eligible entries before channel release.
- Absolute cooldown deadlines are never rewritten by retries.
- Only compatible holder/generation may settle (`reclaim_outage_lease`).

## Capacity exhaustion policy

- Default cap `4096`. Never evict another character's pending state.
- Same-character replace only when generation/revision is not stale.
- Rejected insert is an explicit conflict error; logout preflight refuses unlink.
- Diagnostics: `pending_capacity_rejected`, `pending_stale_rejected`, `pending_retry_attempts`.

## Shutdown reporting semantics

`PersistenceShutdown::Drained` now carries:

- `save_failures`
- `pending_handoffs_remaining`
- `channel_release_failed`

Queue drain is not the same as confirmed character settlement. Channel release
failure is visible. `TimedOut` also reports remaining pending count.

## Verification (this branch)

Commands actually run against disposable `postgres:18` container
`purgatory-12c-c8` / `purgatory_12a_test` on `127.0.0.1:5433` (not
`Purgatory_dev`):

```text
cargo test -p purgatory-server --bin purgatory-server postgres_12c_c9_ -- --ignored --test-threads=1
# 4 passed

cargo test -p purgatory-server --bin purgatory-server pending_handoff_ -- --nocapture
# unit capacity/stale/shutdown report passed

cargo run -p purgatory-content-validator -q
# OK

cargo test -p purgatory-server --bin purgatory-server postgres_12c_c7r_ -- --ignored --test-threads=1
# 15 passed

# Quality gate equivalent (isolated CARGO_TARGET_DIR=target/closeout-gate
# because target/debug/purgatory-server.exe was locked by a live process):
cargo fmt --all -- --check
cargo check --workspace
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo test --workspace
# all passed (TEST_EXIT=0)
```

## Backup / restore and measured load

- C5 backup/restore evidence remains the prior disposable-DB rehearsal in
  [`PHASE_12_C5_BACKUP_RESTORE.md`](PHASE_12_C5_BACKUP_RESTORE.md). Not re-run
  destructively in this closeout; no owner DB touched.
- C6/C8 measured load remains development evidence only
  ([`PHASE_12_C6_MEASURED_LOAD.md`](PHASE_12_C6_MEASURED_LOAD.md),
  [`PHASE_12_C8_FINAL_ACCEPTANCE.md`](PHASE_12_C8_FINAL_ACCEPTANCE.md)).
  Settlement retry is idle/backoff-gated and does not add steady-state work when
  the pending map is empty.

## Operational acceptance mapping

| Requirement | Status |
|---|---|
| Startup unresolved list / no auto-clear | Already shipped (C7R); preserved |
| `--continuity-list-unresolved` / crash-recover fence | Already shipped; deferred rich audit UI to Server Administration |
| Normal-operation pending recovery | Repaired (C9A) |
| Capacity safety | Repaired (C9B) |
| Settlement consistency | Documented + tested staged boundaries (C9C) |
| Truthful shutdown | Repaired (C9D) |
| Authority-loss recoverable handoff | Repaired (C9E) |
| Owner-private live-client isolation / formal Phase exit | Owner acceptance remaining |
| Recovery audit trail GUI | Deferred Server Administration |

## Remaining risks

- Abrupt process crash may still lose **unstaged** cooldowns (accepted exception).
- `OccupancyLease` Drop backup still cannot call leased final handoff (no persist
  handle); continuity stays unresolved until same-process settle or operator crash recovery.
- Formal Phase 12 exit still requires owner private baseline proof and explicit
  `PHASE` advancement decision.

## Persistence Impact

- **Data class:** process-local pending handoff + existing leased cooldown/snapshot/lease rows.
- **Owner / commit boundary:** staged cooldown → applied snapshot → settle/release; pending cleared only after success.
- **Pending:** process-local map; preflight before unlink; worker retry/shutdown settle.
- **Stale / retries:** generation/revision fencing; holder reclaim; backoff.
- **Disconnect / stop:** logout/reconnect preflight; authority-loss still captures handoff.
- **Migrations:** none.
- **Tests:** `postgres_12c_c9_*`, pending capacity/stale unit tests, existing `postgres_12c_c7r_*`.

## Owner acceptance checklist

- [ ] Review this closeout report and branch diff
- [ ] Confirm staged settlement model is accepted
- [ ] Optional: repeat C5 restore rehearsal on a fresh disposable DB
- [ ] Owner-private live-client isolation proof
- [ ] Explicit decision to close Phase 12 / advance `PHASE` (not authorized here)

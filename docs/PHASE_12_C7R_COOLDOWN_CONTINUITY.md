# Phase 12 C7R: Character cooldown continuity

Status: **implemented** on `phase12/c7r-cooldown-continuity`, including revised
Option A admission-time continuity (ADR-0075). This is **not** a Phase 12 exit
and does **not** advance root `PHASE`.

Base: `phase12/c8-final-acceptance` at `bd5ca3640c0c1a9738ce300091811756a5e8961f`.
Branch: `phase12/c7r-cooldown-continuity`.

## Owner-approved contract

All player ability cooldowns, regardless of duration, survive:

- Logout and reconnect
- Client crash and network disconnect
- Character switching
- Clean server shutdown and restart
- Map/channel transitions

**Superseded for death (ADR-0088, 2026-12-14):** authoritative death resets all player ability cooldowns. Ordinary respawn does not restore pre-death cooldowns. RespawnRecovery remains an independent gate. Map/channel/logout/disconnect continuity above is unchanged.

Cooldowns continue expiring while offline (when preserved).

Abrupt server-process crashes may lose or reset **unstaged** cooldown state.
That exception does not weaken item, narrative, or economic durability guarantees.

## Continuity marker (revised Option A)

| Concern | Rule |
|---|---|
| Admission | `admit` sets `continuity=live` + `holder_process_id` atomically before gameplay |
| Clean settlement | Final handoff + release sets `continuity=settled` and expires in place |
| Lease expiry | Does **not** clear unresolved continuity; ordinary admit returns `Unresolved` |
| Outage recovery | Same process only: reclaim live lease + settle process-local `PendingHandoff` |
| Crash recovery | Operator token + expected holder fence → `recovering` settlement-only authority |
| Startup | Lists unresolved sessions; must not auto-clear them (claim-scoped exception: ADR-0087) |

Migration `0006_character_lease_continuity.sql` requires no live (unexpired)
leases. Stop all game servers before applying.

## Implementation

| Concern | Owner | Clock |
|---|---|---|
| Live ability ready-at | `World` → `CooldownTable` keyed by `(EntityId, AbilityId)` | Simulation ticks (30 Hz) |
| Durable ability ready-at | PostgreSQL `character_ability_cooldowns` | Absolute `ready_at_unix_ms` |
| Continuity fence | `character_leases.continuity` + `holder_process_id` | DB `clock_timestamp()` |
| Pending handoff | Process-local map on the persistence worker | Independent of `EntityId` |
| Session handoff | Existing async persistence worker + leased snapshot path | Wall-clock only at capture/restore |

- No PostgreSQL write on every ability activation or simulation tick.
- No parallel persistence subsystem.
- Minimum operator CLI: `--continuity-list-unresolved`, `--continuity-crash-recover`
  (requires `PURGATORY_CRASH_RECOVERY_TOKEN`).

## Operational limitation (owner-accepted)

Characters with unresolved sessions may temporarily remain unavailable after a
server crash until authorized recovery completes. Lease expiry is not proof of
a crash. Committed economic and character progression state remain generation-
fenced and protected.

## Evidence commands run

```text
cargo test -p purgatory-server --bin purgatory-server postgres_12c_c7r_ -- --ignored --test-threads=1
cargo test -p purgatory-persistence --lib -- --ignored --test-threads=1
./scripts/check.ps1
```

Disposable `postgres:18` `purgatory-12c-c8` / `purgatory_12a_test` on
`127.0.0.1:5433`, not `Purgatory_dev`: `postgres_12c_c7r_*` **15 passed**;
persistence ignored lib tests **41 passed**.

## Persistence impact

- **Data class:** durable ability cooldown deadlines + lease continuity marker.
- **Owner / commit boundary:** admission-time `live` marker; leased staging +
  applied snapshot; settle on logout; crash recovery settlement-only path.
- **Pending:** process-local `PendingHandoff` retained across staging/DB failures
  until confirmed settlement; bounded without silent eviction; normal-operation
  worker retry (`KickPendingRetry` + idle batch) in addition to shutdown settle.
  See [`PHASE_12_FINAL_CLOSEOUT.md`](PHASE_12_FINAL_CLOSEOUT.md).
- **Stale / concurrent / retries:** unresolved continuity blocks foreign ordinary
  admit; expired recovering authority cannot grant gameplay; newer recovery
  generations reject older settlement.
- **Disconnect / clean stop / restart:** clean shutdown settles pending handoffs;
  abrupt crash may lose unstaged cooldowns.
- **Migrations:** `0005` cooldowns; `0006` continuity (controlled; no live leases).
- **Tests:** `postgres_12c_c7r_*` including ordinary-login rejection, foreign
  bypass refusal, expired recovery fencing, and crash-recovery cooldown/economy
  preservation.

## Remaining limitations

- Abrupt server-process crash before cooldown staging may lose live cooldown state.
- Unresolved characters stay unavailable until outage settlement or authorized
  crash recovery (accepted availability cost).
- Client-predicted Dash cooldown remains presentation-only.
- Phase 12 exit and `PHASE` advance remain owner decisions.

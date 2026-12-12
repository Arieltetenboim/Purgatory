# Phase 12 C7R: Character cooldown continuity

Status: **implemented** on an isolated branch that contains the C8 integration candidate. Final handoff correctness gaps from the C7R review are closed. This is **not** a Phase 12 exit and does **not** advance root `PHASE`. Abrupt server-process crash durability is **not** required.

Base: `phase12/c8-final-acceptance` at `bd5ca3640c0c1a9738ce300091811756a5e8961f`.
Branch: `phase12/c7r-cooldown-continuity`.

## Owner-approved contract

All player ability cooldowns, regardless of duration, survive:

- Logout and reconnect
- Client crash and network disconnect
- Character switching
- Clean server shutdown and restart
- Map/channel transitions
- Death and ordinary respawn

Cooldowns continue expiring while offline.

Abrupt server-process crashes may lose or reset cooldown state. That exception does not weaken item, narrative, or economic durability guarantees.

## Implementation

| Concern | Owner | Clock |
|---|---|---|
| Live ability ready-at | `World` → `CooldownTable` keyed by `(EntityId, AbilityId)` | Simulation ticks (30 Hz) |
| Durable ability ready-at | PostgreSQL `character_ability_cooldowns` keyed by `(character_id, ability_content_id)` | Absolute `ready_at_unix_ms` |
| Session handoff | Existing async persistence worker + leased snapshot path | Wall-clock only at capture/restore |

- Migration `0005_character_ability_cooldowns.sql` adds the table.
- `PersistentCharacterSnapshot.ability_cooldowns: Option<Vec<DurableAbilityCooldown>>` — `None` leaves rows unchanged; `Some` replaces them only when a snapshot **advances** restore content (`write_restore` / newer revision). Equal-revision same-restore idempotent acks do **not** replace cooldown rows.
- Final logout uses `complete_logout_handoff`: stage cooldowns under the live lease in a separate transaction, require an applied character snapshot (`SnapshotSaveOutcome::permits_lease_release`), then release. Same-process reconnect uses `save_final_character_handoff` (stage + applied save, lease kept for supersede).
- Ignored-stale or failed final snapshots do not release the lease. Successfully staged cooldowns remain durable, so lease expiry cannot observe a cooldown reset.
- Restore loads only unexpired rows and rehydrates simulation ready-at ticks. Ability identity is preserved even when the ability is later un-granted and re-granted.
- No PostgreSQL write on every ability activation or simulation tick. No parallel persistence system and no combat redesign.

## Final handoff guarantees

| Case | Guarantee |
|---|---|
| Applied final save | Cooldowns staged + snapshot applied; lease released on logout |
| Injected / real snapshot storage failure after staging | Lease held; staged cooldowns survive; admit after `expire_lease_for_test` restores them |
| Ignored-stale final handoff | Error; lease held; staged cooldowns survive expiry |
| Equal-revision empty/conflicting cooldown payload | Idempotent restore ack does not clear durable cooldown rows |
| Successful retry after failure | Remaining cooldown restored on reconnect |

## Evidence commands run

```text
cargo test -p purgatory-server --bin purgatory-server postgres_12c_c7r_ -- --ignored --test-threads=1
./scripts/check.ps1
```

Disposable `postgres:18` `purgatory-12c-c8` / `purgatory_12a_test` on `127.0.0.1:5433`, not `Purgatory_dev`: C7R filter **11 passed**.

## Persistence impact

- **Data class:** durable character ability cooldown deadlines (gameplay state).
- **Owner / commit boundary:** leased `replace_ability_cooldowns_leased` staging, then leased character snapshot; logout release only after applied snapshot.
- **Pending:** a queued mid-session snapshot is not a final handoff. Final logout/reconnect awaits the worker outcome.
- **Stale / concurrent / retries:** ignored-stale final handoff fails closed without release; equal-revision idempotent acks do not rewrite cooldowns; empty `Some(vec![])` clears only on a true restore-advancing apply.
- **Disconnect / clean stop / restart:** staged absolute deadlines survive failed/stale final snapshot + lease expiry; clean reopen restores unexpired rows. Abrupt process crash before staging may lose unsaved live cooldowns.
- **Migrations:** database migration `0005` required. No content or protocol migration.
- **Tests:** `postgres_12c_c7r_*` ignored server tests above, including injected failure and lease-expiry recovery.

## Remaining limitations

- Abrupt server-process crash before cooldown staging may lose live cooldown state (owner-approved exception).
- If cooldown staging itself fails because storage is unavailable, the lease stays held; a storage outage that spans lease expiry without a successful stage remains a residual hole (same class as other leased durable writes that never reached the database).
- Client-predicted Dash cooldown remains presentation-only; server `CooldownTable` stays authoritative while live.
- Phase 12 exit and `PHASE` advance remain owner decisions.

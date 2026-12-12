# Phase 12 C7R: Character cooldown continuity

Status: **implemented** on an isolated branch that contains the C8 integration candidate. This is **not** a Phase 12 exit and does **not** advance root `PHASE`. Abrupt server-process crash durability is **not** required.

Base: `phase12/c8-final-acceptance` at `bd5ca3640c0c1a9738ce300091811756a5e8961f`.
Branch: `phase12/c7r-cooldown-continuity`.
Implementation tip: `290f852a76831472105813c3ff338204908d2928`.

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
- `PersistentCharacterSnapshot.ability_cooldowns: Option<Vec<DurableAbilityCooldown>>` — `None` leaves rows unchanged; `Some` replaces them only when the snapshot restore is applied. Stale ignored snapshots cannot clear cooldowns.
- Logout, reconnect stop, disconnect unlink, and mid-session saves that already emit character snapshots capture remaining live cooldowns before despawn.
- `finish_logout` still awaits the leased save before releasing the lease, so a failed save blocks re-entry.
- Restore loads only unexpired rows and rehydrates simulation ready-at ticks. Ability identity is preserved even when the ability is later un-granted and re-granted.
- No PostgreSQL write on every ability activation or simulation tick. No parallel persistence system and no combat redesign.

## Evidence commands run

```text
cargo test -p purgatory-server --bin purgatory-server postgres_12c_c7r_ -- --ignored --test-threads=1
cargo test -p purgatory-server --bin purgatory-server cooldown_continuity --lib
cargo test -p purgatory-server --bin purgatory-server respawn_preserves_ability_cooldowns
```

Disposable `postgres:18` `purgatory-12c-c8` / `purgatory_12a_test` on `127.0.0.1:5433`, not `Purgatory_dev`: C7R filter **7 passed**.
`./scripts/check.ps1` **PASS** (`PURGATORY quality gate OK`).

## Persistence impact

- **Data class:** durable character ability cooldown deadlines (gameplay state).
- **Owner / commit boundary:** existing leased `save_snapshot` transaction on the persistence worker; replace rows only when the snapshot is applied.
- **Pending:** a queued snapshot is not committed until the worker returns success; lease release waits on that success for logout handoff.
- **Stale / concurrent / retries:** ignored-stale snapshots leave cooldown rows untouched; empty `Some(vec![])` only clears when applied.
- **Disconnect / clean stop / restart:** leased logout save captures absolute deadlines; clean reopen restores unexpired rows. Abrupt process crash may lose unsaved live cooldowns.
- **Migrations:** database migration `0005` required. No content or protocol migration.
- **Tests:** `postgres_12c_c7r_*` ignored server tests above.

## Remaining limitations

- Abrupt server-process crash before the final leased save may lose cooldown state.
- Client-predicted Dash cooldown remains presentation-only; server `CooldownTable` stays authoritative while live.
- Phase 12 exit and `PHASE` advance remain owner decisions.

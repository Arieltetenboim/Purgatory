# Phase 12 C7: Cooldown continuity policy

Status: **accepted policy**; **implementation landed in C7R**. Production behavior for ability cooldowns is durable across logout/reconnect/clean restart as of C7R. Phase 12 remains open. Root `PHASE` stays `12.12C`.

Baseline: `phase12/c6-measured-persistence-load` at `56b11f3bec8b520bb753265a8db45a7959c095de`.
Branch: `phase12/c7-cooldown-continuity` (policy). Implementation: [`PHASE_12_C7R_COOLDOWN_CONTINUITY.md`](PHASE_12_C7R_COOLDOWN_CONTINUITY.md).

## Accepted policy

1. **Logout / reconnect must not grant an unintended gameplay advantage by resetting a cooldown.**
2. **Ordinary map / channel transitions preserve ability cooldowns** for the live actor. **Authoritative death resets all player ability cooldowns** (ADR-0088, owner supersession 2026-12-14); ordinary respawn does not restore pre-death cooldowns. RespawnRecovery remains a separate gate.
3. **Cooldowns that must survive a server process restart** use authoritative **durable wall-clock expiry**. Simulation-tick ready-at tables alone are not restart-safe.
4. C7R extends the product rule: **all player ability cooldowns** use that durable wall-clock path across logout, disconnect, character switch, and clean restart, and continue expiring offline. Abrupt process-crash durability remains out of scope.

## Current owner and clock (after C7R)

| Concern | Owner | Clock |
|---|---|---|
| Live ability cooldown ready-at | `World` → `CooldownTable` keyed by `(EntityId, AbilityId)` | Authoritative simulation ticks (`TICK_RATE_HZ = 30`) |
| Durable ability cooldown ready-at | PostgreSQL `character_ability_cooldowns` | Absolute `ready_at_unix_ms` |
| Ability grants | `World` → `AbilityGrantTable` (learned grants are separately durable) | N/A for cooldown |
| Dialogue reopen guard | `PlayerBinding.dialogue_reopen_after_tick` on `GameplayOwner` | Server gameplay ticks; short anti-spam only |

## Behavior

### Logout / reconnect / clean restart

Leased logout and reconnect handoff capture remaining live cooldowns into absolute deadlines, save on the existing persistence worker, and release the lease only after that save succeeds. Re-entry restores only unexpired rows onto the new runtime `EntityId`.

### Ordinary respawn / death

Authoritative lethal damage clears the player's live `CooldownTable` entries (ADR-0088). `handle_respawn` keeps the same `EntityId` and does not reintroduce pre-death cooldowns (`death_resets_ability_cooldowns_and_respawn_keeps_them_clear`).

### Ordinary map / channel transition

`finalize_map_transition` / live entity retention keeps the same actor and its `CooldownTable` entries.

### Dialogue reopen cooldown

Unchanged. Binding-scoped anti-spam only.

## Authored ability cooldowns (current content)

| Ability id | `cooldown_ticks` | Wall time at 30 Hz |
|---|---:|---:|
| `skill.basic.strike` | 15 | 0.50 s |
| `skill.debug.practice_sword_strike` | 15 | 0.50 s |
| `skill.movement.dash` | 60 | 2.00 s |

All of the above now use the C7R durable path.

## Persistence impact

See [`PHASE_12_C7R_COOLDOWN_CONTINUITY.md`](PHASE_12_C7R_COOLDOWN_CONTINUITY.md). Migration `0005_character_ability_cooldowns.sql`.

## Remaining limitations

- Abrupt server-process crash may lose unsaved live cooldowns.
- Client-predicted Dash cooldown remains presentation/prediction only.
- Phase 12 exit remains open for any exit proofs still outstanding outside this continuity work.

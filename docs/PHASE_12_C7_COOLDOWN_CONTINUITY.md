# Phase 12 C7: Cooldown continuity policy

Status: **accepted policy**. Production behavior is unchanged. No schema, protocol, or authority change. Phase 12 remains open. Root `PHASE` stays `12.12C`.

Baseline: `phase12/c6-measured-persistence-load` at `56b11f3bec8b520bb753265a8db45a7959c095de`.
Branch: `phase12/c7-cooldown-continuity`.

## Accepted policy

1. **Logout / reconnect must not grant an unintended gameplay advantage by resetting a cooldown.**
   Short combat cooldowns that expire faster than a realistic logout-and-reenter cycle may remain runtime-only. A future ability whose remaining cooldown would still matter after reconnect must not ship until its continuity rule is implemented (see long-cooldown requirements below).
2. **Ordinary respawn and ordinary map / channel transitions preserve ability cooldowns** for the live actor. This is the existing product default and stays required.
3. **Cooldowns that must survive a server process restart** require authoritative **durable wall-clock expiry** before such abilities are introduced. Simulation-tick ready-at tables are not restart-safe.
4. **Do not persist every short combat cooldown by default.** Persist only when current gameplay, a demonstrated exploit, or an explicit long-cooldown product rule requires continuity across logout or restart.

This slice records the policy and current evidence. It does **not** build a generalized cooldown persistence system.

## Current owner and clock

| Concern | Owner | Clock |
|---|---|---|
| Ability cooldown ready-at | `World` → `CooldownTable` keyed by `(EntityId, AbilityId)` | Authoritative simulation ticks (`TICK_RATE_HZ = 30`) |
| Ability grants | `World` → `AbilityGrantTable` (learned grants are separately durable) | N/A for cooldown |
| Dialogue reopen guard | `PlayerBinding.dialogue_reopen_after_tick` on `GameplayOwner` | Server gameplay ticks; short anti-spam only |

Ability cooldowns are **not** character-record fields and are **not** written by the PostgreSQL durable writer. Persistence has no cooldown rows or columns today.

## Current behavior

### Logout / reconnect

`GameplayOwner::prepare_logout` / `unlink` despawns the live player entity. `World::despawn` → `cleanup_owned_runtime` calls `cooldowns.drop_owner`. Re-entry (`enter_restored` / `enter_placed`) mints a new runtime `EntityId` with an empty cooldown table.

**Effect:** any remaining ability cooldown is cleared by logout or process exit. Server restart has the same outcome because the table is process-local.

### Ordinary respawn

`handle_respawn` keeps the same `EntityId` and calls `World::restore_player_for_placement` → `clear_respawn_restoration_runtime`, which cancels in-flight actions/effects but **does not** drop ability cooldowns.

Covered by existing test `respawn_preserves_ability_cooldowns` in `apps/server/src/network/gameplay.rs`.

### Ordinary map / channel transition

`finalize_map_transition` uses `World::transition_entity`, which moves address/pose on the **same** live entity and does not call `cleanup_owned_runtime` or `cooldowns.drop_owner`.

**Effect:** ability cooldowns continue across portal travel and the existing same-map channel change. C4 already records that the live entity is retained on those paths; this slice adds the cooldown continuity reading of that fact.

### Dialogue reopen cooldown

Separate from ability `CooldownTable`. About `TICK_RATE_HZ / 2` ticks (~0.5 s). Binding-scoped; cleared when the session binding is removed. Not an ability-continuity exploit surface for Phase 12 exit.

## Authored ability cooldowns (current content)

| Ability id | `cooldown_ticks` | Wall time at 30 Hz |
|---|---:|---:|
| `skill.basic.strike` | 12 | 0.40 s |
| `skill.debug.practice_sword_strike` | 12 | 0.40 s |
| `skill.movement.dash` | 60 | 2.00 s |

No other shared ability JSON definitions exist under `content/shared/abilities/` at this baseline.

## Policy vs current abilities

| Ability | Logout clears remaining CD? | Advantage vs reconnect cost? | Violates policy? |
|---|---|---|---|
| Basic strike / practice sword | Yes | No — remaining CD ≤ 0.4 s; reconnect is longer | **No** |
| Dash | Yes | No — remaining CD ≤ 2.0 s; reconnect is longer | **No** |

**Confirmed exploit:** none for currently authored abilities. Logout reset is real, but it does not create a useful combat advantage relative to the time required to leave and re-enter.

No production repair is proposed. Do not add durable short-combat cooldown rows solely to close this policy item.

## Requirements before introducing a long-cooldown ability

A “long” cooldown is any ability timer whose remaining duration could still matter after logout/reconnect or after a server process restart under intended play.

Before shipping such an ability:

1. Define the continuity rule explicitly (survive logout only, survive restart, or intentionally reset).
2. If logout must not clear it, keep authoritative remaining time across unlink/re-enter (character-scoped, not `EntityId`-scoped alone).
3. If restart must not clear it, store an authoritative **durable wall-clock expiry** (or equivalent absolute deadline) on the character durability path; do not rely on simulation-tick ready-at alone.
4. Add focused tests for logout/reconnect and, when restart continuity is required, clean process restart restore.
5. Keep short combat cooldowns runtime-only unless an exploit or product rule forces otherwise.

Stop for review before any schema, protocol, or authority change that implements those requirements. Do not speculate a generic cooldown-persistence framework ahead of a concrete ability.

## Evidence commands run

```text
cargo test -p purgatory-server --bin purgatory-server respawn_preserves_ability_cooldowns
cargo test -p purgatory-simulation cooldown --lib
```

Results on this branch: server `respawn_preserves_ability_cooldowns` passed (1); simulation cooldown filter passed (4).

## Persistence impact

None in this slice. No authored content, durable schema, protocol, or writer behavior changes. Future long-cooldown durability would be a separate, reviewed persistence change under `docs/PERSISTENCE_AND_AUTHORING_CONTRACT.md`.

## Remaining limitations

- Phase 12 exit remains open for any exit proofs still outstanding outside this policy.
- This document does not claim normal-client visual proof of cooldown UX.
- Client-predicted Dash cooldown remains presentation/prediction only; server `CooldownTable` stays authoritative.

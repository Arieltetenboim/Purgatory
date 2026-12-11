# Phase 12 C4: Map and channel continuity

Status: accepted for the existing portal and channel paths. Production behavior is unchanged. Phase 12 remains open. Root `PHASE` stays `12.12C`.

Baseline: `phase12/c3-isolation` at `15a88c6c7c2d2daf17ecbf792deba94801537d1b`.
Branch: `phase12/c4-map-channel-continuity`.
Database: disposable `postgres:18` container `purgatory-12c-c4`, database `purgatory_12a_test` on `127.0.0.1:5433`. `Purgatory_dev` was not used.

## Contract

Existing map and channel transitions must preserve character-owned durable state:

- item identities and ownership
- equipped items
- learned abilities and NPC facts
- persisted HP
- a valid restore location

Later durable operations must still succeed after those transitions.

Channel coverage uses the existing capability only: `DevSetChannel` values `0..=1`, same map, live entity, and default-channel restore placement. No new channel architecture is part of this slice.

## Existing evidence reused

- Portal travel keeps the live entity, destination pose, and current channel.
- Same-map channel change keeps the live entity and transform.
- Restore intent stores map and point. Channel and instance are runtime placement. Login places the character on the default channel.
- `postgres_12c_same_session_snapshot_then_equip_and_drop` proves a portal restore snapshot can be followed by a durable drop in the same session.
- `postgres_12c_damaged_health_survives_logout_restart_map_and_equipment` proves damaged HP survives logout, a stored `map.map2` restore, and later equipment restore.
- Dialogue, reconnect, and equip tests already prove committed items, facts, learned grants, and equipment survive their own paths.

Those records did not exercise an actual portal activation or channel change against the durable character state listed above.

## Added coverage

`postgres_12c_c4_portal_and_channel_preserve_character_owned_state` enters a leased character, equips a practice sword, commits a dialogue reward with a fact, NPC-met marker, heard beat, and learned Dash, then damages HP.

It activates the map 1 portal, waits until the portal snapshot is committed and adopted, and checks item identities, equipment, facts, NPC state, learned Dash, HP, and restore `map.map2` / `default`. Unequip and re-equip then succeed in the same session.

Logout and restart restore that character onto `map.map2` at the authored default point, with the same durable state. Unequip and re-equip succeed after that restore.

The existing channel change to channel 1 keeps the map, item identities, equipment, facts, NPC state, learned Dash, HP, and the `map.map2` restore intent. Drop, unequip, and re-equip then succeed.

The return portal keeps channel 1, writes restore `map.map1` / `default`, and keeps the remaining durable state and HP. A later logout restores `map.map1` at the authored default point on the default channel, with the equipped sword, reward item, facts, NPC-met state, learned Dash, and damaged HP.

## Result

No production defect was confirmed on the portal or existing channel paths. Character-owned durable state listed above survives those transitions, and later durable operations succeed.

## Remaining limitations

- Debug `DevTransition` moves the live character to another map and leaves the previous restore intent unchanged. A later logout therefore restores the earlier map. That debug path is not the player portal transition.
- Channel identity is runtime placement. Login restores the default channel.
- This slice does not claim normal-client visual proof, multi-process channel topology, or a Phase 12 exit.
- Ability cooldown continuity across logout/restart is accepted in
  [`PHASE_12_C7_COOLDOWN_CONTINUITY.md`](PHASE_12_C7_COOLDOWN_CONTINUITY.md).

## Persistence impact

This slice adds a disposable-database regression. It does not change authored content, durable schema, protocol, or the production writer. Portal snapshots continue to commit restore intent and current HP through the existing snapshot path. Item, equipment, fact, and learned-grant rows stay on the existing durable command path.

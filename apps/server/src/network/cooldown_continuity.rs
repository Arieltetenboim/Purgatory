//! Session-boundary projection between live `CooldownTable` ticks and durable
//! wall-clock ability cooldown deadlines (Phase 12 C7R).
//!
//! World stays authoritative during live play. Conversion happens only when
//! capturing or restoring a character snapshot. Simulation systems must not
//! read wall-clock time.

use purgatory_common::ContentId;
use purgatory_persistence::DurableAbilityCooldown;
use purgatory_simulation::{EntityId, TICK_DURATION, World};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[must_use]
pub fn unix_now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| u64::try_from(duration.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

/// Project remaining live cooldowns into absolute durable deadlines.
#[must_use]
pub fn capture_ability_cooldowns(
    world: &World,
    owner: EntityId,
    now_unix_ms: u64,
) -> Vec<DurableAbilityCooldown> {
    let now_tick = world.simulation_tick();
    let mut out = Vec::new();
    for (ability, ready_at) in world.ability_cooldowns_for(owner) {
        let Some(raw) = ability.raw() else {
            continue;
        };
        let remaining_ticks = ready_at.get().saturating_sub(now_tick.get());
        if remaining_ticks == 0 {
            continue;
        }
        let remaining_ms = ticks_to_millis(remaining_ticks);
        let ready_at_unix_ms = now_unix_ms.saturating_add(remaining_ms);
        if ready_at_unix_ms == 0 {
            continue;
        }
        out.push(DurableAbilityCooldown {
            ability_content_id: raw,
            ready_at_unix_ms,
        });
    }
    out.sort_by_key(|row| row.ability_content_id);
    out
}

/// Restore unexpired durable cooldowns onto a newly minted runtime entity.
pub fn apply_ability_cooldowns(
    world: &mut World,
    owner: EntityId,
    cooldowns: &[DurableAbilityCooldown],
    now_unix_ms: u64,
) {
    let now_tick = world.simulation_tick();
    for cooldown in cooldowns {
        if cooldown.ready_at_unix_ms <= now_unix_ms {
            continue;
        }
        let remaining_ms = cooldown.ready_at_unix_ms - now_unix_ms;
        let remaining_ticks = millis_to_ticks_ceil(remaining_ms);
        if remaining_ticks == 0 {
            continue;
        }
        let ability = ContentId::from_raw(cooldown.ability_content_id);
        let ready_at = now_tick.saturating_add_ticks(remaining_ticks);
        let _ = world.set_ability_cooldown(owner, ability, ready_at);
    }
}

#[must_use]
fn ticks_to_millis(ticks: u64) -> u64 {
    let nanos = ticks.saturating_mul(u64::try_from(TICK_DURATION.as_nanos()).unwrap_or(u64::MAX));
    nanos / 1_000_000
}

#[must_use]
fn millis_to_ticks_ceil(millis: u64) -> u64 {
    let duration = Duration::from_millis(millis);
    purgatory_simulation::ticks_from_duration(duration)
}

#[cfg(test)]
mod tests {
    use super::{millis_to_ticks_ceil, ticks_to_millis};
    use purgatory_simulation::TICK_RATE_HZ;

    #[test]
    fn short_and_long_tick_spans_round_trip_with_ceil() {
        let short = u64::from(TICK_RATE_HZ); // ~1 s
        let long = u64::from(TICK_RATE_HZ) * 600; // ~10 min
        for ticks in [12_u64, 60, short, long] {
            let ms = ticks_to_millis(ticks);
            let restored = millis_to_ticks_ceil(ms);
            assert!(
                restored >= ticks,
                "ceil restore must not shorten cooldown ticks={ticks} ms={ms} restored={restored}"
            );
            assert!(
                restored <= ticks + 1,
                "ceil restore must stay near exact ticks={ticks} ms={ms} restored={restored}"
            );
        }
    }
}

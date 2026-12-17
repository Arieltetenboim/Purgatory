//! In-memory channel registry, rebuilt from heartbeats (ADR-0082).

use std::collections::BTreeMap;

use purgatory_world_link::{CHANNEL_DOWN_AFTER, ChannelHeartbeat, ChannelState, ChannelStatus};
use tokio::time::Instant;

#[derive(Debug)]
struct Entry {
    heartbeat: ChannelHeartbeat,
    seen: Instant,
}

#[derive(Debug, Default)]
pub struct Registry {
    channels: BTreeMap<u32, Entry>,
}

#[derive(Debug, Eq, PartialEq)]
pub enum HeartbeatOutcome {
    Accepted,
    /// An older generation of a channel that has restarted since.
    Stale,
}

impl Registry {
    pub fn heartbeat(&mut self, heartbeat: ChannelHeartbeat, now: Instant) -> HeartbeatOutcome {
        match self.channels.get_mut(&heartbeat.channel_id) {
            Some(entry) if heartbeat.generation < entry.heartbeat.generation => {
                HeartbeatOutcome::Stale
            }
            Some(entry) => {
                entry.heartbeat = heartbeat;
                entry.seen = now;
                HeartbeatOutcome::Accepted
            }
            None => {
                self.channels.insert(
                    heartbeat.channel_id,
                    Entry {
                        heartbeat,
                        seen: now,
                    },
                );
                HeartbeatOutcome::Accepted
            }
        }
    }

    /// Status of one channel, or `None` if it never sent a heartbeat.
    pub fn status(&mut self, channel: u32, now: Instant) -> Option<ChannelStatus> {
        let entry = self.channels.get_mut(&channel)?;
        Some(status_of(entry, now))
    }

    pub fn list(&mut self, now: Instant) -> Vec<ChannelStatus> {
        self.channels
            .values_mut()
            .map(|entry| status_of(entry, now))
            .collect()
    }
}

fn status_of(entry: &Entry, now: Instant) -> ChannelStatus {
    let beat = &entry.heartbeat;
    let reserved = beat.reserved;
    let status = if now.duration_since(entry.seen) > CHANNEL_DOWN_AFTER {
        ChannelState::Down
    } else if beat.players.saturating_add(reserved) >= beat.capacity {
        ChannelState::Full
    } else {
        ChannelState::Up
    };
    ChannelStatus {
        id: beat.channel_id,
        name: beat.name.clone(),
        address: beat.address.clone(),
        server_name: beat.server_name.clone(),
        players: beat.players,
        capacity: beat.capacity,
        reserved,
        status,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn beat(id: u32, generation: u64, players: u32) -> ChannelHeartbeat {
        ChannelHeartbeat {
            channel_id: id,
            name: format!("Channel {id}"),
            address: format!("127.0.0.1:500{id}"),
            server_name: "localhost".into(),
            generation,
            players,
            capacity: 2,
            reserved: 0,
        }
    }

    #[test]
    fn channels_go_down_without_heartbeats_and_fill_with_reservations() {
        let start = Instant::now();
        let mut registry = Registry::default();
        assert_eq!(
            registry.heartbeat(beat(1, 1, 0), start),
            HeartbeatOutcome::Accepted
        );
        assert_eq!(registry.status(1, start).unwrap().status, ChannelState::Up);
        let mut reserved = beat(1, 1, 0);
        reserved.reserved = 2;
        registry.heartbeat(reserved, start);
        let full = registry.status(1, start).unwrap();
        assert_eq!(full.status, ChannelState::Full);
        assert_eq!(
            full.players, 0,
            "reservations stay out of the displayed count"
        );
        assert_eq!(full.reserved, 2);
        registry.heartbeat(beat(1, 1, 1), start);
        assert_eq!(registry.status(1, start).unwrap().status, ChannelState::Up);
        let later = start;
        let dead = later + CHANNEL_DOWN_AFTER + Duration::from_millis(1);
        assert_eq!(registry.status(1, dead).unwrap().status, ChannelState::Down);
        assert!(registry.status(2, dead).is_none());
    }

    #[test]
    fn an_older_generation_cannot_replace_a_restarted_channel() {
        let now = Instant::now();
        let mut registry = Registry::default();
        registry.heartbeat(beat(1, 5, 0), now);
        assert_eq!(
            registry.heartbeat(beat(1, 4, 1), now),
            HeartbeatOutcome::Stale
        );
        assert_eq!(registry.status(1, now).unwrap().players, 0);
        assert_eq!(
            registry.heartbeat(beat(1, 6, 1), now),
            HeartbeatOutcome::Accepted
        );
        assert_eq!(registry.list(now).len(), 1);
    }
}

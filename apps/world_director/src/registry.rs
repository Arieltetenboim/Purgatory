//! In-memory channel registry, rebuilt from heartbeats (ADR-0082).

use std::collections::{BTreeMap, VecDeque};

use purgatory_persistence::TRANSFER_ARRIVAL_WINDOW;
use purgatory_world_link::{CHANNEL_DOWN_AFTER, ChannelHeartbeat, ChannelState, ChannelStatus};
use tokio::time::Instant;

#[derive(Debug)]
struct Entry {
    heartbeat: ChannelHeartbeat,
    seen: Instant,
    /// Arrivals granted and not yet reflected in a heartbeat.
    granted: VecDeque<Instant>,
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
                if heartbeat.generation != entry.heartbeat.generation {
                    entry.granted.clear();
                }
                entry.heartbeat = heartbeat;
                entry.seen = now;
                // The heartbeat counts players who already arrived.
                entry.granted.clear();
                HeartbeatOutcome::Accepted
            }
            None => {
                self.channels.insert(
                    heartbeat.channel_id,
                    Entry {
                        heartbeat,
                        seen: now,
                        granted: VecDeque::new(),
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

    /// Count a granted arrival against the target's cap until its next
    /// heartbeat (or the arrival window passes).
    pub fn note_granted(&mut self, channel: u32, now: Instant) {
        if let Some(entry) = self.channels.get_mut(&channel) {
            entry.granted.push_back(now);
        }
    }
}

fn status_of(entry: &mut Entry, now: Instant) -> ChannelStatus {
    while entry
        .granted
        .front()
        .is_some_and(|at| now.duration_since(*at) > TRANSFER_ARRIVAL_WINDOW)
    {
        entry.granted.pop_front();
    }
    let beat = &entry.heartbeat;
    let pending = u32::try_from(entry.granted.len()).unwrap_or(u32::MAX);
    let players = beat.players.saturating_add(pending);
    let status = if now.duration_since(entry.seen) > CHANNEL_DOWN_AFTER {
        ChannelState::Down
    } else if players >= beat.capacity {
        ChannelState::Full
    } else {
        ChannelState::Up
    };
    ChannelStatus {
        id: beat.channel_id,
        name: beat.name.clone(),
        address: beat.address.clone(),
        server_name: beat.server_name.clone(),
        players,
        capacity: beat.capacity,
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
        }
    }

    #[test]
    fn channels_go_down_without_heartbeats_and_fill_with_arrivals() {
        let start = Instant::now();
        let mut registry = Registry::default();
        assert_eq!(
            registry.heartbeat(beat(1, 1, 0), start),
            HeartbeatOutcome::Accepted
        );
        assert_eq!(registry.status(1, start).unwrap().status, ChannelState::Up);
        registry.note_granted(1, start);
        registry.note_granted(1, start);
        assert_eq!(
            registry.status(1, start).unwrap().status,
            ChannelState::Full
        );
        let later = start + TRANSFER_ARRIVAL_WINDOW + Duration::from_secs(1);
        // Still beating (simulate) but grants aged out.
        registry.heartbeat(beat(1, 1, 1), later);
        assert_eq!(registry.status(1, later).unwrap().status, ChannelState::Up);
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

//! In-memory channel registry, rebuilt from heartbeats (ADR-0082).

use std::collections::BTreeMap;

use purgatory_world_link::{
    CHANNEL_DOWN_AFTER, ChannelHeartbeat, ChannelState, ChannelStatus, MembershipEvent,
    MembershipSnapshot, MembershipState,
};
use tokio::time::Instant;

#[derive(Debug)]
struct Entry {
    heartbeat: ChannelHeartbeat,
    seen: Instant,
    /// Highest publication epoch accepted for this channel generation.
    /// Zero means no publication has been accepted since registration.
    membership_epoch: u64,
}

#[derive(Clone, Debug)]
struct Member {
    character_id: u64,
    channel_id: u32,
    channel_generation: u64,
    membership_generation: u64,
    state: MembershipState,
}

#[derive(Debug, Default)]
pub struct Registry {
    channels: BTreeMap<u32, Entry>,
    /// Published membership. A live lease that was never published is absent.
    members: BTreeMap<String, Member>,
}

#[derive(Debug, Eq, PartialEq)]
pub enum MembershipRefusal {
    UnknownChannel,
    StaleChannel,
    StaleMembership,
    Inconsistent,
}

#[derive(Debug, Eq, PartialEq)]
pub enum HeartbeatOutcome {
    /// `reconcile` is true when this registry has no membership for the
    /// generation: the channel was absent, or its generation just advanced.
    Accepted { reconcile: bool },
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
                let advanced = heartbeat.generation > entry.heartbeat.generation;
                let channel_id = heartbeat.channel_id;
                entry.heartbeat = heartbeat;
                entry.seen = now;
                if advanced {
                    entry.membership_epoch = 0;
                    self.members
                        .retain(|_, member| member.channel_id != channel_id);
                }
                HeartbeatOutcome::Accepted {
                    reconcile: advanced,
                }
            }
            None => {
                self.channels.insert(
                    heartbeat.channel_id,
                    Entry {
                        heartbeat,
                        seen: now,
                        membership_epoch: 0,
                    },
                );
                HeartbeatOutcome::Accepted { reconcile: true }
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

    /// Record one membership event. The directory and transfer admission do
    /// not call this. An older membership generation is rejected. The same
    /// generation from the same channel may change state. `left` removes it.
    pub fn apply_membership(&mut self, event: MembershipEvent) -> Result<(), MembershipRefusal> {
        let (generation, _) = self.channel_authority(event.channel_id)?;
        if event.channel_generation != generation {
            return Err(MembershipRefusal::StaleChannel);
        }
        if event.membership_generation == 0 || event.character_id == 0 || event.epoch == 0 {
            return Err(MembershipRefusal::Inconsistent);
        }
        let stored = self
            .channels
            .get(&event.channel_id)
            .map(|entry| entry.membership_epoch)
            .unwrap_or(0);
        if event.epoch > stored.saturating_add(1) {
            return Err(MembershipRefusal::Inconsistent);
        }
        if event.epoch < stored {
            return Err(MembershipRefusal::StaleMembership);
        }
        if event.epoch == stored {
            return self.repeated_event(&event);
        }
        if let Some(existing) = self.members.get(&event.login) {
            if event.membership_generation < existing.membership_generation {
                return Err(MembershipRefusal::StaleMembership);
            }
            if event.membership_generation == existing.membership_generation
                && existing.channel_id != event.channel_id
            {
                return Err(MembershipRefusal::StaleMembership);
            }
        }
        if event.state == MembershipState::Left {
            if self.members.get(&event.login).is_some_and(|existing| {
                existing.channel_id == event.channel_id
                    && event.membership_generation >= existing.membership_generation
            }) {
                self.members.remove(&event.login);
            }
        } else {
            self.members.insert(
                event.login.clone(),
                Member {
                    character_id: event.character_id,
                    channel_id: event.channel_id,
                    channel_generation: event.channel_generation,
                    membership_generation: event.membership_generation,
                    state: event.state,
                },
            );
        }
        if let Some(entry) = self.channels.get_mut(&event.channel_id) {
            entry.membership_epoch = event.epoch;
        }
        Ok(())
    }

    fn repeated_event(&self, event: &MembershipEvent) -> Result<(), MembershipRefusal> {
        let Some(existing) = self.members.get(&event.login) else {
            return if event.state == MembershipState::Left {
                Ok(())
            } else {
                Err(MembershipRefusal::Inconsistent)
            };
        };
        let same = existing.channel_id == event.channel_id
            && existing.channel_generation == event.channel_generation
            && existing.membership_generation == event.membership_generation
            && existing.character_id == event.character_id
            && existing.state == event.state;
        if same {
            Ok(())
        } else {
            Err(MembershipRefusal::Inconsistent)
        }
    }

    /// Replace this channel's members when the snapshot names the current
    /// generation and the same capacity, and it is not larger than that
    /// capacity. A member on another channel is left in place unless this
    /// snapshot has a newer membership generation for that login.
    pub fn reconcile(&mut self, snapshot: MembershipSnapshot) -> Result<(), MembershipRefusal> {
        let (generation, capacity) = self.channel_authority(snapshot.channel_id)?;
        if snapshot.generation != generation {
            return Err(MembershipRefusal::StaleChannel);
        }
        let too_many = usize::try_from(capacity)
            .ok()
            .is_none_or(|limit| snapshot.members.len() > limit);
        if snapshot.capacity != capacity
            || too_many
            || (snapshot.epoch == 0 && !snapshot.members.is_empty())
        {
            return Err(MembershipRefusal::Inconsistent);
        }
        let stored = self
            .channels
            .get(&snapshot.channel_id)
            .map(|entry| entry.membership_epoch)
            .unwrap_or(0);
        if snapshot.epoch < stored {
            return Err(MembershipRefusal::StaleMembership);
        }
        let mut seen = BTreeMap::<String, ()>::new();
        for member in &snapshot.members {
            if seen.insert(member.login.clone(), ()).is_some()
                || member.character_id == 0
                || member.membership_generation == 0
                || member.state == MembershipState::Left
            {
                return Err(MembershipRefusal::Inconsistent);
            }
            if let Some(existing) = self.members.get(&member.login) {
                if member.membership_generation < existing.membership_generation {
                    return Err(MembershipRefusal::StaleMembership);
                }
                if member.membership_generation == existing.membership_generation
                    && existing.channel_id != snapshot.channel_id
                {
                    return Err(MembershipRefusal::StaleMembership);
                }
            }
        }
        let channel_id = snapshot.channel_id;
        let channel_generation = snapshot.generation;
        self.members.retain(|login, member| {
            member.channel_id != channel_id
                || snapshot.members.iter().any(|row| row.login == *login)
        });
        for member in snapshot.members {
            self.members.insert(
                member.login,
                Member {
                    character_id: member.character_id,
                    channel_id,
                    channel_generation,
                    membership_generation: member.membership_generation,
                    state: member.state,
                },
            );
        }
        if let Some(entry) = self.channels.get_mut(&channel_id) {
            entry.membership_epoch = snapshot.epoch;
        }
        Ok(())
    }

    /// Online on a channel that is still heartbeating. Transferring, absent,
    /// and down are not routable. This does not grant a slot.
    pub fn routable(&self, login: &str, now: Instant) -> Option<(u32, u64)> {
        let member = self.members.get(login)?;
        if member.state != MembershipState::Online {
            return None;
        }
        let entry = self.channels.get(&member.channel_id)?;
        if member.channel_generation != entry.heartbeat.generation {
            return None;
        }
        if status_of(entry, now).status == ChannelState::Down {
            return None;
        }
        Some((member.channel_id, member.character_id))
    }

    fn channel_authority(&self, channel_id: u32) -> Result<(u64, u32), MembershipRefusal> {
        let entry = self
            .channels
            .get(&channel_id)
            .ok_or(MembershipRefusal::UnknownChannel)?;
        Ok((entry.heartbeat.generation, entry.heartbeat.capacity))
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
        generation: beat.generation,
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
            HeartbeatOutcome::Accepted { reconcile: true }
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
            HeartbeatOutcome::Accepted { reconcile: true }
        );
        assert_eq!(registry.list(now).len(), 1);
    }

    fn event(generation: u64, epoch: u64, state: MembershipState) -> MembershipEvent {
        MembershipEvent {
            channel_id: 1,
            channel_generation: 1,
            membership_generation: generation,
            epoch,
            login: "alice".into(),
            character_id: 7,
            state,
        }
    }

    fn member(
        login: &str,
        generation: u64,
        state: MembershipState,
    ) -> purgatory_world_link::MembershipMember {
        purgatory_world_link::MembershipMember {
            login: login.into(),
            character_id: 7,
            membership_generation: generation,
            state,
        }
    }

    #[test]
    fn a_live_lease_without_a_publish_is_not_routable() {
        let now = Instant::now();
        let mut registry = Registry::default();
        registry.heartbeat(beat(1, 1, 0), now);
        assert!(registry.routable("alice", now).is_none());
        registry
            .apply_membership(event(4, 1, MembershipState::Online))
            .unwrap();
        assert_eq!(registry.routable("alice", now), Some((1, 7)));
        registry
            .apply_membership(event(4, 1, MembershipState::Online))
            .unwrap();
        registry
            .apply_membership(event(5, 2, MembershipState::Transferring))
            .unwrap();
        assert!(
            registry.routable("alice", now).is_none(),
            "transferring is not routable to an unready destination"
        );
        registry
            .apply_membership(event(5, 3, MembershipState::Online))
            .unwrap();
        assert_eq!(registry.routable("alice", now), Some((1, 7)));
        registry
            .apply_membership(event(4, 4, MembershipState::Left))
            .unwrap_err();
        assert_eq!(registry.routable("alice", now), Some((1, 7)));
        registry
            .apply_membership(event(5, 4, MembershipState::Left))
            .unwrap();
        assert!(registry.routable("alice", now).is_none());
    }

    #[test]
    fn stale_generation_and_an_oversized_snapshot_are_rejected() {
        let now = Instant::now();
        let mut registry = Registry::default();
        registry.heartbeat(beat(1, 5, 0), now);
        let mut stale = event(1, 1, MembershipState::Online);
        stale.channel_generation = 4;
        assert_eq!(
            registry.apply_membership(stale),
            Err(MembershipRefusal::StaleChannel)
        );
        registry
            .apply_membership({
                let mut current = event(2, 1, MembershipState::Online);
                current.channel_generation = 5;
                current
            })
            .unwrap();
        let mut older = event(1, 2, MembershipState::Online);
        older.channel_generation = 5;
        assert_eq!(
            registry.apply_membership(older),
            Err(MembershipRefusal::StaleMembership)
        );
        assert_eq!(registry.routable("alice", now), Some((1, 7)));
        let oversized = MembershipSnapshot {
            channel_id: 1,
            generation: 5,
            epoch: 1,
            capacity: 2,
            members: vec![
                member("a", 3, MembershipState::Online),
                member("b", 3, MembershipState::Online),
                member("c", 3, MembershipState::Transferring),
            ],
        };
        assert_eq!(
            registry.reconcile(oversized),
            Err(MembershipRefusal::Inconsistent)
        );
        assert_eq!(
            registry.routable("alice", now),
            Some((1, 7)),
            "a rejected snapshot changes nothing"
        );
        let mut wrong_cap = beat(1, 5, 0);
        wrong_cap.capacity = 2;
        registry.heartbeat(wrong_cap, now);
        assert_eq!(
            registry.reconcile(MembershipSnapshot {
                channel_id: 1,
                generation: 5,
                epoch: 1,
                capacity: 9,
                members: vec![member("alice", 2, MembershipState::Online)],
            }),
            Err(MembershipRefusal::Inconsistent)
        );
    }

    #[test]
    fn a_new_channel_generation_drops_members_until_they_reconcile() {
        let now = Instant::now();
        let mut registry = Registry::default();
        registry.heartbeat(beat(1, 1, 0), now);
        registry.heartbeat(beat(2, 1, 0), now);
        registry
            .apply_membership(event(3, 1, MembershipState::Online))
            .unwrap();
        registry
            .apply_membership(MembershipEvent {
                channel_id: 2,
                channel_generation: 1,
                membership_generation: 8,
                epoch: 1,
                login: "bob".into(),
                character_id: 9,
                state: MembershipState::Online,
            })
            .unwrap();
        registry.heartbeat(beat(1, 2, 0), now);
        assert!(registry.routable("alice", now).is_none());
        assert_eq!(registry.routable("bob", now), Some((2, 9)));
        assert_eq!(
            registry.status(1, now).unwrap().status,
            ChannelState::Up,
            "membership does not change the heartbeat population"
        );
        assert_eq!(
            registry.reconcile(MembershipSnapshot {
                channel_id: 1,
                generation: 1,
                epoch: 1,
                capacity: 2,
                members: vec![member("alice", 3, MembershipState::Online)],
            }),
            Err(MembershipRefusal::StaleChannel)
        );
        registry
            .reconcile(MembershipSnapshot {
                channel_id: 1,
                generation: 2,
                epoch: 1,
                capacity: 2,
                members: vec![member("alice", 3, MembershipState::Online)],
            })
            .unwrap();
        assert_eq!(registry.routable("alice", now), Some((1, 7)));
        assert_eq!(
            registry.reconcile(MembershipSnapshot {
                channel_id: 1,
                generation: 2,
                epoch: 2,
                capacity: 2,
                members: vec![member("bob", 4, MembershipState::Online)],
            }),
            Err(MembershipRefusal::StaleMembership),
            "an older generation cannot take bob from channel 2"
        );
        assert_eq!(registry.routable("bob", now), Some((2, 9)));
        let down = now + CHANNEL_DOWN_AFTER + Duration::from_millis(1);
        assert!(registry.routable("alice", down).is_none());
    }

    #[test]
    fn reconciling_the_channel_capacity_is_timed_separately_from_population() {
        let now = Instant::now();
        let mut registry = Registry::default();
        let mut beat = beat(1, 1, 0);
        beat.capacity = 200;
        registry.heartbeat(beat, now);
        let members = (0..200)
            .map(|index| purgatory_world_link::MembershipMember {
                login: format!("user{index:02}"),
                character_id: 1,
                membership_generation: 1,
                state: MembershipState::Online,
            })
            .collect();
        let started = std::time::Instant::now();
        registry
            .reconcile(MembershipSnapshot {
                channel_id: 1,
                generation: 1,
                epoch: 1,
                capacity: 200,
                members,
            })
            .unwrap();
        eprintln!(
            "WAVE3_RECONCILE members=200 us={}",
            started.elapsed().as_micros()
        );
        assert_eq!(registry.status(1, now).unwrap().players, 0);
        assert_eq!(registry.routable("user00", now), Some((1, 1)));
        assert!(registry.routable("user199", now).is_some());
    }

    #[test]
    fn a_fresh_registry_asks_for_the_roster_without_a_failed_heartbeat() {
        let now = Instant::now();
        let mut registry = Registry::default();
        assert_eq!(
            registry.heartbeat(beat(1, 4, 1), now),
            HeartbeatOutcome::Accepted { reconcile: true }
        );
        registry
            .apply_membership({
                let mut published = event(9, 1, MembershipState::Online);
                published.channel_generation = 4;
                published
            })
            .unwrap();
        registry
            .reconcile(MembershipSnapshot {
                channel_id: 1,
                generation: 4,
                epoch: 1,
                capacity: 2,
                members: vec![member("alice", 9, MembershipState::Online)],
            })
            .unwrap();
        assert_eq!(
            registry.heartbeat(beat(1, 4, 1), now),
            HeartbeatOutcome::Accepted { reconcile: false }
        );
        assert_eq!(registry.routable("alice", now), Some((1, 7)));

        let mut restarted = Registry::default();
        assert_eq!(
            restarted.heartbeat(beat(1, 4, 1), now),
            HeartbeatOutcome::Accepted { reconcile: true }
        );
        assert!(restarted.routable("alice", now).is_none());
        restarted
            .reconcile(MembershipSnapshot {
                channel_id: 1,
                generation: 4,
                epoch: 40,
                capacity: 2,
                members: vec![member("alice", 9, MembershipState::Online)],
            })
            .unwrap();
        assert_eq!(restarted.routable("alice", now), Some((1, 7)));
        assert_eq!(
            restarted.heartbeat(beat(1, 3, 1), now),
            HeartbeatOutcome::Stale
        );
        assert_eq!(restarted.routable("alice", now), Some((1, 7)));
        assert_eq!(
            restarted.heartbeat(beat(1, 4, 1), now),
            HeartbeatOutcome::Accepted { reconcile: false }
        );
    }

    #[test]
    fn an_older_snapshot_cannot_erase_or_restore_a_newer_publication() {
        let now = Instant::now();
        let mut registry = Registry::default();
        registry.heartbeat(beat(1, 1, 2), now);
        let installed = event(4, 1, MembershipState::Online);
        registry.apply_membership(installed.clone()).unwrap();
        registry.apply_membership(installed).unwrap();
        let mut carol = event(6, 2, MembershipState::Online);
        carol.login = "carol".into();
        carol.character_id = 11;
        registry.apply_membership(carol).unwrap();
        assert_eq!(
            registry.reconcile(MembershipSnapshot {
                channel_id: 1,
                generation: 1,
                epoch: 1,
                capacity: 2,
                members: vec![member("alice", 4, MembershipState::Online)],
            }),
            Err(MembershipRefusal::StaleMembership)
        );
        assert_eq!(registry.routable("carol", now), Some((1, 11)));

        registry
            .apply_membership(event(6, 3, MembershipState::Left))
            .unwrap();
        assert!(registry.routable("alice", now).is_none());
        assert_eq!(
            registry.reconcile(MembershipSnapshot {
                channel_id: 1,
                generation: 1,
                epoch: 2,
                capacity: 2,
                members: vec![member("alice", 6, MembershipState::Online)],
            }),
            Err(MembershipRefusal::StaleMembership)
        );
        assert!(registry.routable("alice", now).is_none());

        registry
            .apply_membership(event(7, 4, MembershipState::Transferring))
            .unwrap();
        assert_eq!(
            registry.reconcile(MembershipSnapshot {
                channel_id: 1,
                generation: 1,
                epoch: 3,
                capacity: 2,
                members: vec![member("alice", 7, MembershipState::Online)],
            }),
            Err(MembershipRefusal::StaleMembership)
        );
        assert!(registry.routable("alice", now).is_none());

        assert_eq!(
            registry.apply_membership(event(8, 6, MembershipState::Online)),
            Err(MembershipRefusal::Inconsistent)
        );
        registry
            .reconcile(MembershipSnapshot {
                channel_id: 1,
                generation: 1,
                epoch: 8,
                capacity: 2,
                members: vec![member("alice", 8, MembershipState::Online)],
            })
            .unwrap();
        assert_eq!(registry.routable("alice", now), Some((1, 7)));
        assert!(
            registry.routable("carol", now).is_none(),
            "a current snapshot still removes a member the channel no longer has"
        );
        registry
            .reconcile(MembershipSnapshot {
                channel_id: 1,
                generation: 1,
                epoch: 8,
                capacity: 2,
                members: vec![member("alice", 8, MembershipState::Online)],
            })
            .unwrap();

        assert_eq!(
            registry.heartbeat(beat(1, 2, 0), now),
            HeartbeatOutcome::Accepted { reconcile: true }
        );
        assert!(registry.routable("alice", now).is_none());
        assert_eq!(
            registry.reconcile(MembershipSnapshot {
                channel_id: 1,
                generation: 1,
                epoch: 8,
                capacity: 2,
                members: vec![member("alice", 8, MembershipState::Online)],
            }),
            Err(MembershipRefusal::StaleChannel)
        );
    }
}

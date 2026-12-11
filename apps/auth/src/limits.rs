//! Per-client rate limits and login lockout state kept in memory.
//!
//! All maps are bounded. They reset when the service restarts; the
//! account-wide lockout of real accounts is stored on the account row. A
//! deployment with several auth processes needs a shared limiter (not in
//! Phase 2).
//!
//! Requests never scan a map. When a map is full, a new key evicts one
//! existing entry (an expired one when a short look finds it); nothing is
//! refused because the map is full. [`RateLimiter::sweep`] and
//! [`AttemptLock::sweep`] drop expired entries and run on a timer, off the
//! request path (`AuthState::spawn_sweeper`).

use std::collections::HashMap;
use std::hash::Hash;
use std::net::IpAddr;

/// Largest number of tracked keys per map.
pub const MAX_TRACKED: usize = 100_000;
/// How many entries an eviction looks at for a better victim.
const EVICTION_PROBE: usize = 32;

/// Fixed-window limit: `limit` requests per `window_secs` per client.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WindowLimit {
    pub limit: u32,
    pub window_secs: u64,
}

pub const LOGIN_LIMIT: WindowLimit = WindowLimit {
    limit: 20,
    window_secs: 60,
};
pub const REGISTER_LIMIT: WindowLimit = WindowLimit {
    limit: 5,
    window_secs: 600,
};
pub const REFRESH_LIMIT: WindowLimit = WindowLimit {
    limit: 60,
    window_secs: 60,
};

/// Lockout of one login name: `max_failures` failed attempts lock it for
/// `lock_secs`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LockRule {
    pub max_failures: u32,
    pub lock_secs: u64,
}

/// Lockout of one login name for one client network (see [`network_key`]).
/// A single source can lock a name only for itself.
pub const CLIENT_LOCK: LockRule = LockRule {
    max_failures: 5,
    lock_secs: 15 * 60,
};

/// Lockout of one login name for everyone: failures summed over all client
/// networks. High enough that locking a player out needs many networks.
pub const NAME_LOCK: LockRule = LockRule {
    max_failures: 50,
    lock_secs: 15 * 60,
};

/// The key a client is rate limited by. IPv6 clients are grouped by /64,
/// since one host usually controls a whole /64.
#[must_use]
pub fn client_key(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V4(_) => ip,
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return IpAddr::V4(v4);
            }
            let mut octets = v6.octets();
            octets[8..].fill(0);
            IpAddr::V6(octets.into())
        }
    }
}

/// The client network a per-client lockout is keyed by: IPv4 /24, IPv6 /48.
/// Coarser than [`client_key`] so that rotating addresses inside one
/// allocation does not buy fresh guesses or extra lockout weight.
#[must_use]
pub fn network_key(ip: IpAddr) -> IpAddr {
    match client_key(ip) {
        IpAddr::V4(v4) => {
            let mut octets = v4.octets();
            octets[3] = 0;
            IpAddr::V4(octets.into())
        }
        IpAddr::V6(v6) => {
            let mut octets = v6.octets();
            octets[6..].fill(0);
            IpAddr::V6(octets.into())
        }
    }
}

/// Remove one entry to make room: the first of a few probed entries that
/// `expendable` accepts, else the first one.
fn evict_one<K: Clone + Eq + Hash, V>(
    map: &mut HashMap<K, V>,
    mut expendable: impl FnMut(&V) -> bool,
) {
    let mut first = None;
    let mut chosen = None;
    for (key, value) in map.iter().take(EVICTION_PROBE) {
        if first.is_none() {
            first = Some(key.clone());
        }
        if expendable(value) {
            chosen = Some(key.clone());
            break;
        }
    }
    if let Some(key) = chosen.or(first) {
        map.remove(&key);
    }
}

#[derive(Debug)]
pub struct RateLimiter {
    rule: WindowLimit,
    windows: HashMap<IpAddr, (u64, u32)>,
    max_tracked: usize,
}

impl RateLimiter {
    #[must_use]
    pub fn new(rule: WindowLimit) -> Self {
        Self::with_capacity(rule, MAX_TRACKED)
    }

    #[must_use]
    pub fn with_capacity(rule: WindowLimit, max_tracked: usize) -> Self {
        Self {
            rule,
            windows: HashMap::new(),
            max_tracked: max_tracked.max(1),
        }
    }

    /// Count one request. `Err(retry_after_secs)` when over the limit.
    pub fn check(&mut self, ip: IpAddr, now: u64) -> Result<(), u64> {
        let key = client_key(ip);
        let window = self.rule.window_secs;
        if !self.windows.contains_key(&key) && self.windows.len() >= self.max_tracked {
            evict_one(&mut self.windows, |(start, _)| {
                now >= start.saturating_add(window)
            });
        }
        let entry = self.windows.entry(key).or_insert((now, 0));
        if now >= entry.0.saturating_add(window) {
            *entry = (now, 0);
        }
        if entry.1 >= self.rule.limit {
            return Err(entry.0.saturating_add(window).saturating_sub(now).max(1));
        }
        entry.1 += 1;
        Ok(())
    }

    /// Drop windows that have ended.
    pub fn sweep(&mut self, now: u64) {
        let window = self.rule.window_secs;
        self.windows
            .retain(|_, (start, _)| now < start.saturating_add(window));
    }

    #[cfg(test)]
    #[must_use]
    pub fn len(&self) -> usize {
        self.windows.len()
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct LockEntry {
    /// Failures counted so far, attempts still being checked included.
    failures: u32,
    locked_until: u64,
    /// Last reservation, for forgetting idle entries.
    touched: u64,
}

/// A counted attempt. Settle it with [`AttemptLock::release`] when the
/// password was never checked, [`AttemptLock::succeed`] when it was right;
/// a wrong password needs nothing more.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Reservation {
    /// `Some(until)` when this attempt used the last failure and locked the key.
    pub locks_until: Option<u64>,
}

/// Failed-attempt lockout for keys (login names, or a name and a client
/// network). An attempt is counted as a failure *before* the password is
/// checked ([`Self::reserve`]), so concurrent attempts cannot check more
/// passwords than `max_failures` between two locks; a right password clears
/// the count.
#[derive(Debug)]
pub struct AttemptLock<K> {
    rule: LockRule,
    entries: HashMap<K, LockEntry>,
    max_tracked: usize,
    /// When set, an unlocked entry untouched this long is forgotten by the
    /// sweep. When not, counts are kept like the account row keeps them.
    idle_reset_secs: Option<u64>,
}

impl<K: Clone + Eq + Hash> AttemptLock<K> {
    #[must_use]
    pub fn new(rule: LockRule, idle_reset_secs: Option<u64>) -> Self {
        Self::with_capacity(rule, idle_reset_secs, MAX_TRACKED)
    }

    #[must_use]
    pub fn with_capacity(rule: LockRule, idle_reset_secs: Option<u64>, max_tracked: usize) -> Self {
        Self {
            rule,
            entries: HashMap::new(),
            max_tracked: max_tracked.max(1),
            idle_reset_secs,
        }
    }

    /// Count an attempt on `key`. `Err(until)` while it is locked, and then
    /// nothing is counted.
    pub fn reserve(&mut self, key: &K, now: u64) -> Result<Reservation, u64> {
        if !self.entries.contains_key(key) && self.entries.len() >= self.max_tracked {
            // Prefer an entry that holds no lock and no failures.
            evict_one(&mut self.entries, |entry| {
                entry.locked_until <= now && entry.failures == 0
            });
        }
        let entry = self.entries.entry(key.clone()).or_default();
        if entry.locked_until > now {
            return Err(entry.locked_until);
        }
        entry.touched = now;
        entry.failures = entry.failures.saturating_add(1);
        if entry.failures >= self.rule.max_failures {
            entry.failures = 0;
            entry.locked_until = now.saturating_add(self.rule.lock_secs);
            return Ok(Reservation {
                locks_until: Some(entry.locked_until),
            });
        }
        Ok(Reservation { locks_until: None })
    }

    /// Undo a reservation whose password was never checked (busy, store
    /// failure, a lock found elsewhere).
    pub fn release(&mut self, key: &K, reservation: Reservation) {
        let Some(entry) = self.entries.get_mut(key) else {
            return;
        };
        match reservation.locks_until {
            Some(until) if entry.locked_until == until => {
                entry.locked_until = 0;
                entry.failures = self.rule.max_failures.saturating_sub(1);
            }
            Some(_) => {}
            None => entry.failures = entry.failures.saturating_sub(1),
        }
    }

    /// The password was right: forget the key's failures and any lock.
    pub fn succeed(&mut self, key: &K) {
        self.entries.remove(key);
    }

    /// Forget `key` entirely (a name that has just become an account).
    pub fn forget(&mut self, key: &K) {
        self.entries.remove(key);
    }

    /// `Some(until)` while `key` is locked.
    #[cfg(test)]
    #[must_use]
    pub fn locked_until(&self, key: &K, now: u64) -> Option<u64> {
        self.entries
            .get(key)
            .and_then(|entry| (entry.locked_until > now).then_some(entry.locked_until))
    }

    /// Drop entries that hold nothing: no lock and no failures, or (with
    /// an idle reset) no lock and no attempt for that long.
    pub fn sweep(&mut self, now: u64) {
        let idle = self.idle_reset_secs;
        self.entries.retain(|_, entry| {
            if entry.locked_until > now {
                return true;
            }
            if entry.failures == 0 {
                return false;
            }
            idle.is_none_or(|idle| now < entry.touched.saturating_add(idle))
        });
    }

    #[cfg(test)]
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{Ipv4Addr, Ipv6Addr};

    const NOW: u64 = 1_000_000;

    fn v4(a: u8, b: u8, c: u8, d: u8) -> IpAddr {
        IpAddr::V4(Ipv4Addr::new(a, b, c, d))
    }

    #[test]
    fn a_client_over_its_window_is_refused_until_the_window_ends() {
        let mut limiter = RateLimiter::new(WindowLimit {
            limit: 3,
            window_secs: 60,
        });
        let ip = v4(10, 0, 0, 1);
        let other = v4(10, 0, 0, 2);
        for _ in 0..3 {
            assert!(limiter.check(ip, NOW).is_ok());
        }
        assert_eq!(limiter.check(ip, NOW + 10), Err(50));
        assert!(limiter.check(other, NOW + 10).is_ok());
        assert!(limiter.check(ip, NOW + 60).is_ok());
    }

    #[test]
    fn ipv6_clients_share_their_64_and_mapped_ipv4_is_ipv4() {
        let a: IpAddr = "2001:db8:1:2::1".parse().unwrap();
        let b: IpAddr = "2001:db8:1:2:ffff::9".parse().unwrap();
        assert_eq!(client_key(a), client_key(b));
        let mapped = IpAddr::V6(Ipv4Addr::new(192, 0, 2, 1).to_ipv6_mapped());
        assert_eq!(client_key(mapped), v4(192, 0, 2, 1));
        assert_ne!(client_key(a), client_key(IpAddr::V6(Ipv6Addr::LOCALHOST)));
    }

    #[test]
    fn lockout_networks_are_ipv4_24_and_ipv6_48() {
        assert_eq!(network_key(v4(203, 0, 113, 9)), v4(203, 0, 113, 0));
        assert_eq!(
            network_key(v4(203, 0, 113, 9)),
            network_key(v4(203, 0, 113, 200))
        );
        assert_ne!(
            network_key(v4(203, 0, 113, 9)),
            network_key(v4(203, 0, 114, 9))
        );
        let a: IpAddr = "2001:db8:1:2::1".parse().unwrap();
        let b: IpAddr = "2001:db8:1:ff00::1".parse().unwrap();
        let c: IpAddr = "2001:db8:2::1".parse().unwrap();
        assert_eq!(network_key(a), network_key(b));
        assert_ne!(network_key(a), network_key(c));
        let mapped = IpAddr::V6(Ipv4Addr::new(192, 0, 2, 1).to_ipv6_mapped());
        assert_eq!(network_key(mapped), v4(192, 0, 2, 0));
    }

    #[test]
    fn a_full_limiter_evicts_instead_of_refusing_new_clients() {
        let rule = WindowLimit {
            limit: 1,
            window_secs: 60,
        };
        let mut limiter = RateLimiter::with_capacity(rule, 2);
        assert!(limiter.check(v4(1, 0, 0, 1), NOW).is_ok());
        assert!(limiter.check(v4(1, 0, 0, 2), NOW).is_ok());
        // Full, nothing expired: a new client is still served.
        assert!(limiter.check(v4(1, 0, 0, 3), NOW).is_ok());
        assert_eq!(limiter.len(), 2);
        // The newcomer is tracked and limited like anyone else.
        assert!(limiter.check(v4(1, 0, 0, 3), NOW).is_err());
    }

    #[test]
    fn eviction_prefers_an_expired_window() {
        let rule = WindowLimit {
            limit: 1,
            window_secs: 60,
        };
        let mut limiter = RateLimiter::with_capacity(rule, 2);
        assert!(limiter.check(v4(1, 0, 0, 1), NOW).is_ok());
        assert!(limiter.check(v4(1, 0, 0, 2), NOW + 50).is_ok());
        assert!(limiter.check(v4(1, 0, 0, 3), NOW + 70).is_ok());
        assert!(
            limiter.check(v4(1, 0, 0, 2), NOW + 70).is_err(),
            "the live window was kept and the ended one evicted"
        );
    }

    #[test]
    fn sweeping_drops_only_ended_windows() {
        let mut limiter = RateLimiter::new(LOGIN_LIMIT);
        assert!(limiter.check(v4(1, 0, 0, 1), NOW).is_ok());
        assert!(limiter.check(v4(1, 0, 0, 2), NOW + 30).is_ok());
        limiter.sweep(NOW + 60);
        assert_eq!(limiter.len(), 1);
        limiter.sweep(NOW + 90);
        assert_eq!(limiter.len(), 0);
    }

    #[test]
    fn attempts_are_counted_before_the_check_and_the_last_one_locks() {
        let mut lock = AttemptLock::new(
            LockRule {
                max_failures: 3,
                lock_secs: 900,
            },
            None,
        );
        let key = "ghost".to_string();
        // Three attempts in flight at once: the third takes the last slot.
        let a = lock.reserve(&key, NOW).unwrap();
        let b = lock.reserve(&key, NOW).unwrap();
        let c = lock.reserve(&key, NOW).unwrap();
        assert_eq!(a.locks_until, None);
        assert_eq!(b.locks_until, None);
        assert_eq!(c.locks_until, Some(NOW + 900));
        assert_eq!(
            lock.reserve(&key, NOW),
            Err(NOW + 900),
            "a fourth is refused"
        );
        assert_eq!(lock.locked_until(&key, NOW + 899), Some(NOW + 900));
        assert_eq!(lock.locked_until(&key, NOW + 900), None);
        assert_eq!(lock.locked_until(&"other".to_string(), NOW), None);
        assert!(lock.reserve(&key, NOW + 900).is_ok(), "the lock ends");
    }

    #[test]
    fn released_and_successful_attempts_do_not_count() {
        let rule = LockRule {
            max_failures: 2,
            lock_secs: 900,
        };
        let mut lock = AttemptLock::new(rule, None);
        let key = "ann".to_string();
        let first = lock.reserve(&key, NOW).unwrap();
        lock.release(&key, first);
        let second = lock.reserve(&key, NOW).unwrap();
        assert_eq!(
            second.locks_until, None,
            "the released attempt was not counted"
        );
        let locking = lock.reserve(&key, NOW).unwrap();
        assert!(locking.locks_until.is_some());
        lock.release(&key, locking);
        assert_eq!(
            lock.locked_until(&key, NOW),
            None,
            "releasing the locking attempt unlocks"
        );
        lock.succeed(&key);
        assert_eq!(lock.len(), 0);
        assert_eq!(lock.reserve(&key, NOW).unwrap().locks_until, None);
    }

    #[test]
    fn a_full_lockout_map_still_tracks_new_names() {
        let rule = LockRule {
            max_failures: 2,
            lock_secs: 900,
        };
        let mut lock = AttemptLock::with_capacity(rule, None, 2);
        for name in ["a", "b"] {
            lock.reserve(&name.to_string(), NOW).unwrap();
        }
        // Full: a new name is tracked (one old entry goes), never waved through.
        let key = "c".to_string();
        assert_eq!(lock.reserve(&key, NOW).unwrap().locks_until, None);
        assert!(lock.reserve(&key, NOW).unwrap().locks_until.is_some());
        assert_eq!(lock.reserve(&key, NOW), Err(NOW + 900));
        assert_eq!(lock.len(), 2);
    }

    #[test]
    fn sweeping_keeps_locks_and_forgets_idle_entries_only_with_an_idle_reset() {
        let rule = LockRule {
            max_failures: 3,
            lock_secs: 100,
        };
        let mut idle = AttemptLock::new(rule, Some(100));
        let mut kept = AttemptLock::new(rule, None);
        for lock in [&mut idle, &mut kept] {
            lock.reserve(&"counted".to_string(), NOW).unwrap();
            for _ in 0..3 {
                let _ = lock.reserve(&"locked".to_string(), NOW);
            }
            let released = lock.reserve(&"released".to_string(), NOW).unwrap();
            lock.release(&"released".to_string(), released);
        }
        idle.sweep(NOW + 99);
        kept.sweep(NOW + 99);
        assert_eq!(idle.len(), 2, "the released entry holds nothing");
        assert_eq!(kept.len(), 2);
        idle.sweep(NOW + 100);
        kept.sweep(NOW + 100);
        assert_eq!(idle.len(), 0, "idle count and ended lock forgotten");
        assert_eq!(
            kept.len(),
            1,
            "a count is kept like the account row keeps it"
        );
    }
}

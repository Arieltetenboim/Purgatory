//! Per-client rate limits and lockout for names that are not accounts.
//!
//! Both are bounded in-process maps. They reset when the service restarts;
//! account lockout itself is stored on the account row. A deployment with
//! several auth processes needs a shared limiter (not in Phase 2).

use std::collections::HashMap;
use std::net::IpAddr;

/// Largest number of tracked clients or names per map. When a map is full,
/// expired entries are dropped; if it is still full the new key is refused
/// rate-limit tracking and treated as over the limit, so a flood of distinct
/// addresses cannot grow memory or bypass the limit.
pub const MAX_TRACKED: usize = 100_000;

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

/// The key a client is limited by. IPv6 clients are grouped by /64, since
/// one host usually controls a whole /64.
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
            max_tracked,
        }
    }

    /// Count one request. `Err(retry_after_secs)` when over the limit.
    pub fn check(&mut self, ip: IpAddr, now: u64) -> Result<(), u64> {
        let key = client_key(ip);
        let window = self.rule.window_secs;
        if !self.windows.contains_key(&key) && self.windows.len() >= self.max_tracked {
            self.windows
                .retain(|_, (start, _)| now < start.saturating_add(window));
            if self.windows.len() >= self.max_tracked {
                return Err(window);
            }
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
}

/// Lockout for login names that have no account, so a locked response does
/// not reveal whether an account exists. Same limits as account lockout.
#[derive(Debug)]
pub struct NameLockout {
    entries: HashMap<String, (u32, u64)>,
    max_failures: u32,
    lock_secs: u64,
    max_tracked: usize,
}

impl NameLockout {
    #[must_use]
    pub fn new(max_failures: u32, lock_secs: u64) -> Self {
        Self {
            entries: HashMap::new(),
            max_failures,
            lock_secs,
            max_tracked: MAX_TRACKED,
        }
    }

    /// `Some(until)` while `name` is locked.
    #[must_use]
    pub fn locked_until(&self, name: &str, now: u64) -> Option<u64> {
        self.entries
            .get(name)
            .and_then(|(_, until)| (*until > now).then_some(*until))
    }

    /// Count a failure. Returns `Some(until)` when this failure locks the name.
    pub fn record_failure(&mut self, name: &str, now: u64) -> Option<u64> {
        if !self.entries.contains_key(name) && self.entries.len() >= self.max_tracked {
            self.entries
                .retain(|_, (failures, until)| *until > now || *failures > 0);
            if self.entries.len() >= self.max_tracked {
                // Keep memory bounded; the per-client limit still applies.
                self.entries.retain(|_, (_, until)| *until > now);
                if self.entries.len() >= self.max_tracked {
                    return None;
                }
            }
        }
        let entry = self.entries.entry(name.to_string()).or_insert((0, 0));
        entry.0 += 1;
        if entry.0 >= self.max_failures {
            entry.0 = 0;
            entry.1 = now.saturating_add(self.lock_secs);
            return Some(entry.1);
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{Ipv4Addr, Ipv6Addr};

    const NOW: u64 = 1_000_000;

    #[test]
    fn a_client_over_its_window_is_refused_until_the_window_ends() {
        let mut limiter = RateLimiter::new(WindowLimit {
            limit: 3,
            window_secs: 60,
        });
        let ip = IpAddr::V4(Ipv4Addr::new(10, 0, 0, 1));
        let other = IpAddr::V4(Ipv4Addr::new(10, 0, 0, 2));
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
        assert_eq!(client_key(mapped), IpAddr::V4(Ipv4Addr::new(192, 0, 2, 1)));
        assert_ne!(client_key(a), client_key(IpAddr::V6(Ipv6Addr::LOCALHOST)));
    }

    #[test]
    fn a_full_limiter_refuses_new_clients_instead_of_growing() {
        let rule = WindowLimit {
            limit: 5,
            window_secs: 60,
        };
        let mut limiter = RateLimiter::with_capacity(rule, 2);
        assert!(
            limiter
                .check(IpAddr::V4(Ipv4Addr::new(1, 0, 0, 1)), NOW)
                .is_ok()
        );
        assert!(
            limiter
                .check(IpAddr::V4(Ipv4Addr::new(1, 0, 0, 2)), NOW)
                .is_ok()
        );
        assert!(
            limiter
                .check(IpAddr::V4(Ipv4Addr::new(1, 0, 0, 3)), NOW)
                .is_err()
        );
        // Once the old windows expire there is room again.
        assert!(
            limiter
                .check(IpAddr::V4(Ipv4Addr::new(1, 0, 0, 3)), NOW + 60)
                .is_ok()
        );
        assert!(limiter.windows.len() <= 2);
    }

    #[test]
    fn unknown_names_lock_after_the_same_number_of_failures() {
        let mut lockout = NameLockout::new(3, 900);
        assert_eq!(lockout.record_failure("ghost", NOW), None);
        assert_eq!(lockout.record_failure("ghost", NOW), None);
        assert_eq!(lockout.record_failure("ghost", NOW), Some(NOW + 900));
        assert_eq!(lockout.locked_until("ghost", NOW + 899), Some(NOW + 900));
        assert_eq!(lockout.locked_until("ghost", NOW + 900), None);
        assert_eq!(lockout.locked_until("other", NOW), None);
    }
}

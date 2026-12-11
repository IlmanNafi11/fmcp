//! In-memory login throttle keyed by `(ip, email)`, plus a per-email budget.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use fmcp_core::error::FmcpError;

/// One login attempt subject: same IP with a different email is a different key.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ThrottleKey {
    pub ip: String,
    pub email: String,
}

/// Sliding-window failure counter.
///
/// `check` rejects when the `(ip, email)` pair has `max_attempts` failures
/// inside the window, OR when the email alone (across all IPs) has
/// `max_attempts * 4` failures. The per-email budget is a distributed-attack
/// brake: an attacker rotating IPs still trips it, while a single-IP
/// attacker needs 4x the per-pair budget to lock out a victim email — no
/// worse than the old pair-only behavior for the common case, and the email
/// budget only matters once failures come from many IPs.
///
/// Pruning is per-key on every op; a full sweep runs only when the pair map
/// grows past [`SWEEP_THRESHOLD`] keys, so the hot path stays O(1)-ish
/// instead of retaining the whole map per check.
pub struct LoginThrottle {
    max_attempts: u32,
    window: Duration,
    attempts: Mutex<ThrottleState>,
}

const SWEEP_THRESHOLD: usize = 1024;

#[derive(Default)]
struct ThrottleState {
    by_pair: HashMap<ThrottleKey, Vec<Instant>>,
    by_email: HashMap<String, Vec<Instant>>,
}

impl LoginThrottle {
    pub fn new(max_attempts: u32, window: Duration) -> Self {
        Self {
            max_attempts,
            window,
            attempts: Mutex::new(ThrottleState::default()),
        }
    }

    /// Reject the key once it has `max_attempts` failures inside the window,
    /// or the email has `max_attempts * 4` failures across all IPs.
    pub fn check(&self, key: &ThrottleKey) -> Result<(), FmcpError> {
        let mut state = self.lock();
        self.prune_pair(&mut state, key);
        self.prune_email(&mut state, &key.email);
        let pair_count = state.by_pair.get(key).map_or(0, |times| times.len());
        let email_count = state
            .by_email
            .get(&key.email)
            .map_or(0, |times| times.len());
        let email_budget = (self.max_attempts as usize).saturating_mul(4);
        if pair_count >= self.max_attempts as usize || email_count >= email_budget {
            return Err(FmcpError::Auth("too_many_attempts".into()));
        }
        Ok(())
    }

    pub fn record_failure(&self, key: &ThrottleKey) {
        let mut state = self.lock();
        if state.by_pair.len() > SWEEP_THRESHOLD {
            self.prune_all(&mut state);
        }
        self.prune_pair(&mut state, key);
        self.prune_email(&mut state, &key.email);
        let now = Instant::now();
        state.by_pair.entry(key.clone()).or_default().push(now);
        state
            .by_email
            .entry(key.email.clone())
            .or_default()
            .push(now);
    }

    /// Forget a pair after a successful login by that `(ip, email)`.
    ///
    /// Deliberately does NOT touch the shared `by_email` budget: one
    /// successful login (which an attacker can obtain with their own
    /// valid account from a single IP) must not reset the distributed
    /// failure count accumulated against a victim email from other IPs.
    /// The email entry ages out by the sliding window instead.
    pub fn clear(&self, key: &ThrottleKey) {
        let mut state = self.lock();
        state.by_pair.remove(key);
    }

    fn prune_pair(&self, state: &mut ThrottleState, key: &ThrottleKey) {
        prune_key(&mut state.by_pair, key, self.window);
    }

    fn prune_email(&self, state: &mut ThrottleState, email: &str) {
        prune_key(&mut state.by_email, &email.to_owned(), self.window);
    }

    fn prune_all(&self, state: &mut ThrottleState) {
        let now = Instant::now();
        let window = self.window;
        state.by_pair.retain(|_, times| {
            times.retain(|at| now.duration_since(*at) < window);
            !times.is_empty()
        });
        state.by_email.retain(|_, times| {
            times.retain(|at| now.duration_since(*at) < window);
            !times.is_empty()
        });
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, ThrottleState> {
        // A poisoned lock still holds a consistent map: recover instead of panicking.
        self.attempts
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

fn prune_key<K: Eq + std::hash::Hash>(
    map: &mut HashMap<K, Vec<Instant>>,
    key: &K,
    window: Duration,
) {
    let now = Instant::now();
    if let Some(times) = map.get_mut(key) {
        times.retain(|at| now.duration_since(*at) < window);
    }
    if map.get(key).is_some_and(|t| t.is_empty()) {
        map.remove(key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(ip: &str, email: &str) -> ThrottleKey {
        ThrottleKey {
            ip: ip.into(),
            email: email.into(),
        }
    }

    #[test]
    fn locks_after_max_attempts_per_key_only() {
        let t = LoginThrottle::new(3, Duration::from_secs(60));
        let k1 = key("1.1.1.1", "a@b.c");
        let k2 = key("1.1.1.1", "x@y.z");
        for _ in 0..3 {
            t.record_failure(&k1);
        }
        assert!(matches!(t.check(&k1), Err(FmcpError::Auth(_))));
        assert!(
            t.check(&k2).is_ok(),
            "admin lain di IP sama tidak ikut terkunci"
        );
    }

    #[test]
    fn below_max_attempts_is_allowed() {
        let t = LoginThrottle::new(3, Duration::from_secs(60));
        let k = key("1.1.1.1", "a@b.c");
        t.record_failure(&k);
        t.record_failure(&k);
        assert!(t.check(&k).is_ok());
    }

    #[test]
    fn clear_unlocks_key() {
        let t = LoginThrottle::new(1, Duration::from_secs(60));
        let k = key("1.1.1.1", "a@b.c");
        t.record_failure(&k);
        assert!(t.check(&k).is_err());
        t.clear(&k);
        assert!(t.check(&k).is_ok());
    }

    #[test]
    fn clear_does_not_reset_shared_email_budget() {
        // max_attempts=3 -> email budget = 12. Saturate the email budget
        // from rotating IPs, then a successful login clears only its own
        // pair: the shared budget must still reject a fresh IP.
        let t = LoginThrottle::new(3, Duration::from_secs(60));
        for i in 0..12 {
            t.record_failure(&key(&format!("10.0.0.{i}"), "victim@b.c"));
        }
        let own = key("10.0.0.0", "victim@b.c");
        t.clear(&own);
        // The shared budget still trips even for the cleared pair's IP.
        assert!(t.check(&own).is_err(), "email budget must still trip");
        let fresh = key("203.0.113.9", "victim@b.c");
        assert!(
            matches!(t.check(&fresh), Err(FmcpError::Auth(_))),
            "clear must not reset the shared email budget"
        );
    }

    #[tokio::test]
    async fn window_expiry_unlocks() {
        let t = LoginThrottle::new(1, Duration::from_millis(20));
        let k = key("i", "e");
        t.record_failure(&k);
        assert!(t.check(&k).is_err());
        tokio::time::sleep(Duration::from_millis(40)).await;
        assert!(t.check(&k).is_ok());
    }

    #[test]
    fn email_budget_trips_across_distributed_ips() {
        // max_attempts=3 -> email budget = 12. No single pair reaches 3, but
        // 12 failures against the same email from rotating IPs must trip.
        let t = LoginThrottle::new(3, Duration::from_secs(60));
        for i in 0..12 {
            let k = key(&format!("10.0.0.{i}"), "victim@b.c");
            t.record_failure(&k);
            let _ = i;
        }
        let fresh = key("203.0.113.9", "victim@b.c");
        assert!(matches!(t.check(&fresh), Err(FmcpError::Auth(_))));
        // A different email is unaffected.
        assert!(t.check(&key("203.0.113.9", "other@b.c")).is_ok());
    }

    #[test]
    fn email_budget_not_tripped_below_threshold() {
        let t = LoginThrottle::new(3, Duration::from_secs(60));
        for i in 0..11 {
            t.record_failure(&key(&format!("10.0.1.{i}"), "victim@b.c"));
        }
        assert!(t.check(&key("203.0.113.9", "victim@b.c")).is_ok());
    }

    #[test]
    fn sweep_path_prunes_stale_keys_when_map_grows() {
        let t = LoginThrottle::new(5, Duration::from_millis(30));
        for i in 0..(SWEEP_THRESHOLD + 4) {
            t.record_failure(&key(&format!("192.0.2.{i}"), "stale@b.c"));
        }
        std::thread::sleep(Duration::from_millis(40));
        // Trigger a sweep via a fresh record past the threshold.
        t.record_failure(&key("198.51.100.1", "fresh@b.c"));
        let state = t.lock();
        // Stale pair (only 1 failure, expired) is gone after the sweep; the
        // long-lived throttle behavior (check allows) is preserved.
        assert!(
            !state.by_pair.contains_key(&key("192.0.2.0", "stale@b.c"))
                || state
                    .by_pair
                    .get(&key("192.0.2.0", "stale@b.c"))
                    .is_some_and(|v| v.is_empty()),
            "sweep should have pruned the stale entry"
        );
    }
}

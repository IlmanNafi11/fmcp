//! In-memory login throttle keyed by `(ip, email)`, plus a per-email
//! exponential backoff (never a hard per-email lockout: an attacker
//! rotating IPs must not be able to lock the legitimate admin out).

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
/// `check` hard-rejects only the `(ip, email)` pair once it has
/// `max_attempts` failures inside the window: that pair is the
/// attacker's own address, so locking it out cannot hurt anyone else.
/// Failures against one email spread across many IPs do NOT hard-lock
/// the email — that would let an attacker deny the legitimate admin
/// access to their own account (login-lockout DoS). Instead those
/// failures only grow an exponential `backoff` delay applied before
/// password verification slows distributed guessing for everyone,
/// while the owner still gets in (just slowly) and a successful login
/// clears the accumulated budget.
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

/// Failures per email (across all IPs) tolerated before any backoff.
const BACKOFF_FREE_FAILURES: usize = 3;
/// Delay after the first billable failure; doubles per extra failure.
const BACKOFF_BASE: Duration = Duration::from_millis(250);
/// Hard ceiling for the per-email backoff delay.
const BACKOFF_CAP: Duration = Duration::from_secs(30);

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

    /// Hard-reject the `(ip, email)` pair once it has `max_attempts`
    /// failures inside the window. Per-email state never hard-rejects
    /// (see [`LoginThrottle::backoff`]).
    pub fn check(&self, key: &ThrottleKey) -> Result<(), FmcpError> {
        let mut state = self.lock();
        self.prune_pair(&mut state, key);
        let pair_count = state.by_pair.get(key).map_or(0, |times| times.len());
        if pair_count >= self.max_attempts as usize {
            return Err(FmcpError::Auth("too_many_attempts".into()));
        }
        Ok(())
    }

    /// Exponential delay to apply before verifying the password, based
    /// on failures against this email across all IPs in the window.
    ///
    /// The first [`BACKOFF_FREE_FAILURES`] failures are free (typos by
    /// the legitimate owner must not be punished); beyond that the delay
    /// doubles per extra failure from [`BACKOFF_BASE`] up to
    /// [`BACKOFF_CAP`]. This replaces the old hard per-email lockout,
    /// which an IP-rotating attacker could trip deliberately to deny
    /// the real admin access to their own account.
    pub fn backoff(&self, key: &ThrottleKey) -> Duration {
        let state = self.lock();
        // Count only failures still inside the window, but do NOT
        // prune here: pruning on read made the delay flap (a login
        // right at the window edge could see the count drop and the
        // delay collapse to zero, then the next failure pushed it
        // straight back up). The delay is a pure function of the
        // in-window failure count; stale entries are reclaimed by
        // `record_failure`/`check` pruning and the periodic sweep.
        let now = Instant::now();
        let failures = state.by_email.get(&key.email).map_or(0, |times| {
            times
                .iter()
                .filter(|at| now.duration_since(**at) < self.window)
                .count()
        });
        let extra = failures.saturating_sub(BACKOFF_FREE_FAILURES);
        if extra == 0 {
            return Duration::ZERO;
        }
        // Cap the shift so the multiplication can never overflow; the
        // 30 s cap binds long before the shift cap does.
        let shift = (extra.saturating_sub(1)).min(10) as u32;
        let millis = BACKOFF_BASE.as_millis().saturating_mul(1u128 << shift);
        Duration::from_millis(millis.min(BACKOFF_CAP.as_millis()) as u64)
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
    /// Also resets the shared per-email failure budget: whoever just
    /// proved the password is the account owner, and the budget's only
    /// effect is a bounded delay (see [`LoginThrottle::backoff`]), so
    /// resetting it cannot reopen a password-guessing path — failures
    /// recorded after the reset rebuild the delay from zero, and the
    /// per-pair hard lock still applies per attacking address.
    pub fn clear(&self, key: &ThrottleKey) {
        let mut state = self.lock();
        state.by_pair.remove(key);
        state.by_email.remove(&key.email);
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
    fn clear_resets_email_backoff_budget() {
        // Saturate the per-email budget from rotating IPs, then a
        // successful login (clear) resets the backoff to zero: proving
        // the password is the owner, and the next failures rebuild the
        // delay from scratch instead of inheriting the attacker's.
        let t = LoginThrottle::new(3, Duration::from_secs(60));
        for i in 0..12 {
            t.record_failure(&key(&format!("10.0.0.{i}"), "victim@b.c"));
        }
        let own = key("10.0.0.0", "victim@b.c");
        assert!(t.backoff(&own) > Duration::ZERO);
        t.clear(&own);
        assert_eq!(
            t.backoff(&own),
            Duration::ZERO,
            "clear must reset the email budget"
        );
        assert!(t.check(&own).is_ok(), "cleared pair must be allowed");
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
    fn email_failures_never_hard_lock_out_across_distributed_ips() {
        // Login-lockout DoS regression: failures against one email from
        // many IPs must never hard-reject a fresh IP — they only grow
        // the backoff delay. The legitimate owner always gets in.
        let t = LoginThrottle::new(3, Duration::from_secs(60));
        for i in 0..12 {
            let k = key(&format!("10.0.0.{i}"), "victim@b.c");
            t.record_failure(&k);
        }
        let fresh = key("203.0.113.9", "victim@b.c");
        assert!(t.check(&fresh).is_ok(), "no hard per-email lockout allowed");
        assert!(
            t.backoff(&fresh) > Duration::ZERO,
            "distributed failures must still slow guessing"
        );
        // A different email is unaffected.
        assert!(t.check(&key("203.0.113.9", "other@b.c")).is_ok());
        assert_eq!(t.backoff(&key("203.0.113.9", "other@b.c")), Duration::ZERO);
    }

    #[test]
    fn backoff_is_free_below_threshold_and_grows_exponentially() {
        let t = LoginThrottle::new(3, Duration::from_secs(60));
        let fresh = key("203.0.113.9", "v@b.c");
        // First BACKOFF_FREE_FAILURES are free.
        for i in 0..BACKOFF_FREE_FAILURES {
            t.record_failure(&key(&format!("10.1.0.{i}"), "v@b.c"));
        }
        assert_eq!(t.backoff(&fresh), Duration::ZERO);
        // 4th failure -> BACKOFF_BASE; each extra failure doubles it.
        t.record_failure(&key("10.1.0.99", "v@b.c"));
        let b1 = t.backoff(&fresh);
        assert_eq!(b1, BACKOFF_BASE);
        t.record_failure(&key("10.1.0.100", "v@b.c"));
        let b2 = t.backoff(&fresh);
        assert_eq!(b2, BACKOFF_BASE * 2);
        assert!(b2 > b1);
    }

    #[test]
    fn backoff_is_capped() {
        let t = LoginThrottle::new(3, Duration::from_secs(60));
        for i in 0..100u32 {
            t.record_failure(&key(&format!("10.2.{}.{}", i / 250, i % 250), "v@b.c"));
        }
        let b = t.backoff(&key("203.0.113.9", "v@b.c"));
        assert_eq!(b, BACKOFF_CAP);
        assert!(b <= Duration::from_secs(30));
    }

    #[test]
    fn sweep_path_prunes_stale_keys_when_map_grows() {
        // Deterministic: backdate the stale entries directly instead of
        // sleeping past a tiny window (the old sleep-based version
        // flaked under parallel load: inserts themselves took longer
        // than the 30 ms window, so entries expired mid-fill).
        let t = LoginThrottle::new(5, Duration::from_secs(60));
        for i in 0..(SWEEP_THRESHOLD + 4) {
            t.record_failure(&key(&format!("192.0.2.{i}"), "stale@b.c"));
        }
        {
            let mut state = t.lock();
            let old = Instant::now() - Duration::from_secs(120);
            for times in state.by_pair.values_mut() {
                times.iter_mut().for_each(|at| *at = old);
            }
            for times in state.by_email.values_mut() {
                times.iter_mut().for_each(|at| *at = old);
            }
        }
        // Trigger a sweep via a fresh record past the threshold.
        t.record_failure(&key("198.51.100.1", "fresh@b.c"));
        let state = t.lock();
        // The sweep must have evicted every expired entry outright:
        // the stale pair and its per-email counter, and nothing stale
        // may linger as an empty vec.
        assert!(
            !state.by_pair.contains_key(&key("192.0.2.0", "stale@b.c")),
            "sweep must evict the expired pair entry"
        );
        assert!(
            !state.by_email.contains_key("stale@b.c"),
            "sweep must evict the expired per-email entry"
        );
        assert!(
            state.by_pair.values().all(|v| !v.is_empty()),
            "no empty pair entries may survive the sweep"
        );
        assert!(
            state.by_email.values().all(|v| !v.is_empty()),
            "no empty email entries may survive the sweep"
        );
    }
}

//! In-memory login throttle keyed by `(ip, email)`.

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
/// inflight: login attempts, entries expire with window
pub struct LoginThrottle {
    max_attempts: u32,
    window: Duration,
    attempts: Mutex<HashMap<ThrottleKey, Vec<Instant>>>,
}

impl LoginThrottle {
    pub fn new(max_attempts: u32, window: Duration) -> Self {
        Self {
            max_attempts,
            window,
            attempts: Mutex::new(HashMap::new()),
        }
    }

    /// Reject the key once it has `max_attempts` failures inside the window.
    pub fn check(&self, key: &ThrottleKey) -> Result<(), FmcpError> {
        let mut attempts = self.lock();
        prune(&mut attempts, self.window);
        match attempts.get(key) {
            Some(times) if times.len() >= self.max_attempts as usize => {
                Err(FmcpError::Auth("too_many_attempts".into()))
            }
            _ => Ok(()),
        }
    }

    pub fn record_failure(&self, key: &ThrottleKey) {
        let mut attempts = self.lock();
        prune(&mut attempts, self.window);
        attempts
            .entry(key.clone())
            .or_default()
            .push(Instant::now());
    }

    /// Forget a key after a successful login.
    pub fn clear(&self, key: &ThrottleKey) {
        self.lock().remove(key);
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<ThrottleKey, Vec<Instant>>> {
        // A poisoned lock still holds a consistent map: recover instead of panicking.
        self.attempts
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

fn prune(attempts: &mut HashMap<ThrottleKey, Vec<Instant>>, window: Duration) {
    let now = Instant::now();
    attempts.retain(|_, times| {
        times.retain(|at| now.duration_since(*at) < window);
        !times.is_empty()
    });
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

    #[tokio::test]
    async fn window_expiry_unlocks() {
        let t = LoginThrottle::new(1, Duration::from_millis(20));
        let k = key("i", "e");
        t.record_failure(&k);
        assert!(t.check(&k).is_err());
        tokio::time::sleep(Duration::from_millis(40)).await;
        assert!(t.check(&k).is_ok());
    }
}

//! Exponential backoff with jitter (plan 02 task 5).
//!
//! `next(attempt)` returns a duration in `[base·2^attempt, 3·base·2^attempt)`
//! (uniform jitter), capped at `max`. `base = 1 s`, `max = 60 s` are the
//! production defaults.

use std::time::Duration;

#[derive(Debug, Clone, Copy)]
pub struct Backoff {
    base: Duration,
    max: Duration,
}

impl Backoff {
    pub fn new(base: Duration, max: Duration) -> Self {
        Self { base, max }
    }

    /// Default policy: base 1 s, max 60 s.
    pub fn default_policy() -> Self {
        Self::new(Duration::from_secs(1), Duration::from_secs(60))
    }

    /// Sleep delay for `attempt` (0-based). Exponential growth with uniform
    /// jitter in `[d, 3d)`, capped at `max`. Jitter prevents synchronized
    /// reconnect storms across servers.
    pub fn next(&self, attempt: u32) -> Duration {
        let shift = attempt.min(20); // saturate the exponent, then cap below
        let exp = self.base.saturating_mul(1u32 << shift);
        let capped = exp.min(self.max);
        // Jitter: uniform in [capped, 3·capped) but never above max.
        let factor: f64 = rand::random::<f64>() * 2.0; // [0, 2)
        let jittered = capped.mul_f64(1.0 + factor);
        jittered.min(self.max)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attempt_zero_is_base_to_double_base() {
        let b = Backoff::new(Duration::from_secs(1), Duration::from_secs(60));
        for _ in 0..20 {
            let d = b.next(0);
            assert!(
                d >= Duration::from_secs(1) && d < Duration::from_secs(3),
                "{d:?}"
            );
        }
    }

    #[test]
    fn attempt_one_is_two_to_six_seconds() {
        let b = Backoff::new(Duration::from_secs(1), Duration::from_secs(60));
        for _ in 0..20 {
            let d = b.next(1);
            assert!(
                d >= Duration::from_secs(2) && d < Duration::from_secs(6),
                "{d:?}"
            );
        }
    }

    #[test]
    fn never_exceeds_max() {
        let b = Backoff::new(Duration::from_millis(100), Duration::from_secs(1));
        for attempt in 0..40u32 {
            assert!(b.next(attempt) <= Duration::from_secs(1));
        }
    }

    #[test]
    fn large_attempts_stay_at_max() {
        let b = Backoff::default_policy();
        assert_eq!(b.next(30), Duration::from_secs(60));
        assert_eq!(b.next(u32::MAX), Duration::from_secs(60));
    }

    #[test]
    fn attempt_20_does_not_overflow() {
        let b = Backoff::new(Duration::from_secs(1), Duration::from_secs(60));
        // 1 s << 20 = ~12 days; saturating math must keep it at max.
        assert_eq!(b.next(20), Duration::from_secs(60));
        assert_eq!(b.next(21), Duration::from_secs(60));
    }
}

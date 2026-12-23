//! Limits failed sign-ins: after a few failures in a window, sign-in is locked for a while,
//! doubling on every further lockout. A successful sign-in clears the list.
//!
//! The limiter is global (Haul has one user): it also protects the Argon2 check from being
//! flooded by unauthenticated requests, which would otherwise block the tokio workers.

use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::{Duration, Instant};

const WINDOW: Duration = Duration::from_secs(10 * 60);
const MAX_FAILURES: usize = 5;
const FIRST_LOCK: Duration = Duration::from_secs(60);
const MAX_LOCK: Duration = Duration::from_secs(15 * 60);

#[derive(Default)]
struct State {
    failures: VecDeque<Instant>,
    locked_until: Option<Instant>,
    lockouts: u32,
}

pub struct LoginLimiter {
    state: Mutex<State>,
}

impl Default for LoginLimiter {
    fn default() -> Self {
        Self::new()
    }
}

impl LoginLimiter {
    pub fn new() -> Self {
        Self {
            state: Mutex::new(State::default()),
        }
    }

    /// Seconds until a sign-in may be tried again, or `None` when it is allowed now.
    pub fn locked_for(&self) -> Option<u64> {
        self.locked_for_at(Instant::now())
    }

    fn locked_for_at(&self, now: Instant) -> Option<u64> {
        let state = self.state.lock().unwrap();
        let until = state.locked_until?;
        (until > now).then(|| (until - now).as_secs().max(1))
    }

    /// Counts one failed sign-in and returns the new lock time in seconds if it locked.
    pub fn record_failure(&self) -> Option<u64> {
        self.record_failure_at(Instant::now())
    }

    fn record_failure_at(&self, now: Instant) -> Option<u64> {
        let mut state = self.state.lock().unwrap();
        while state
            .failures
            .front()
            .is_some_and(|t| now.duration_since(*t) > WINDOW)
        {
            state.failures.pop_front();
        }
        state.failures.push_back(now);
        if state.failures.len() < MAX_FAILURES {
            return None;
        }
        state.failures.clear();
        state.lockouts = state.lockouts.saturating_add(1);
        let shift = state.lockouts.saturating_sub(1).min(8);
        let lock = FIRST_LOCK.saturating_mul(1 << shift).min(MAX_LOCK);
        state.locked_until = Some(now + lock);
        Some(lock.as_secs())
    }

    pub fn record_success(&self) {
        let mut state = self.state.lock().unwrap();
        state.failures.clear();
        state.locked_until = None;
        state.lockouts = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locks_after_five_failures_and_grows() {
        let limiter = LoginLimiter::new();
        let start = Instant::now();
        for i in 1..MAX_FAILURES {
            assert_eq!(
                limiter.record_failure_at(start + Duration::from_secs(i as u64)),
                None
            );
        }
        assert_eq!(limiter.locked_for_at(start + Duration::from_secs(10)), None);
        assert_eq!(
            limiter.record_failure_at(start + Duration::from_secs(10)),
            Some(FIRST_LOCK.as_secs())
        );
        assert_eq!(
            limiter.locked_for_at(start + Duration::from_secs(10)),
            Some(60)
        );
        assert_eq!(
            limiter.locked_for_at(start + Duration::from_secs(69)),
            Some(1)
        );
        assert_eq!(limiter.locked_for_at(start + Duration::from_secs(71)), None);
    }

    #[test]
    fn success_clears_failures() {
        let limiter = LoginLimiter::new();
        let now = Instant::now();
        for _ in 0..MAX_FAILURES - 1 {
            limiter.record_failure_at(now);
        }
        limiter.record_success();
        for _ in 0..MAX_FAILURES - 1 {
            assert_eq!(limiter.record_failure_at(now), None);
        }
    }

    #[test]
    fn old_failures_expire() {
        let limiter = LoginLimiter::new();
        let start = Instant::now();
        for _ in 0..MAX_FAILURES - 1 {
            limiter.record_failure_at(start);
        }
        let later = start + WINDOW + Duration::from_secs(1);
        assert_eq!(limiter.record_failure_at(later), None);
    }

    #[test]
    fn repeated_lockouts_double_and_cap() {
        let limiter = LoginLimiter::new();
        let mut now = Instant::now();
        let mut last = 0;
        for _ in 0..6 {
            let mut waited = None;
            for _ in 0..MAX_FAILURES {
                waited = limiter.record_failure_at(now);
            }
            let secs = waited.unwrap();
            assert!(secs >= last);
            last = secs;
            now += Duration::from_secs(secs + 1);
        }
        assert_eq!(last, MAX_LOCK.as_secs());
    }
}

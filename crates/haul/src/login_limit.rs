//! Limits failed sign-ins: after a few failures in a window, sign-in is locked for a minute.
//! A successful sign-in clears the list. The lock does not grow: it also holds for the user, and
//! a stranger must not keep them out for long.
//!
//! The limiter is global (Haul has one user): it also protects the Argon2 check from being
//! flooded by unauthenticated requests, which would otherwise block the tokio workers.

use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::{Duration, Instant};

const WINDOW: Duration = Duration::from_secs(10 * 60);
const MAX_FAILURES: usize = 5;
const LOCK: Duration = Duration::from_secs(60);

#[derive(Default)]
struct State {
    failures: VecDeque<Instant>,
    locked_until: Option<Instant>,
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
        state.locked_until = Some(now + LOCK);
        Some(LOCK.as_secs())
    }

    pub fn record_success(&self) {
        let mut state = self.state.lock().unwrap();
        state.failures.clear();
        state.locked_until = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locks_after_five_failures() {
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
            Some(LOCK.as_secs())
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
    fn repeated_lockouts_do_not_grow() {
        let limiter = LoginLimiter::new();
        let mut now = Instant::now();
        for _ in 0..6 {
            for _ in 1..MAX_FAILURES {
                assert_eq!(limiter.record_failure_at(now), None);
            }
            assert_eq!(limiter.record_failure_at(now), Some(60));
            now += LOCK + Duration::from_secs(1);
            assert_eq!(limiter.locked_for_at(now), None);
        }
    }
}

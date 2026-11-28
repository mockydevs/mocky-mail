//! Failed sign-ins, counted per client address and per account: after a
//! few free tries every further failure locks that key out for twice as
//! long as the last time (30 seconds, then a minute, … up to an hour).

use std::collections::HashMap;
use std::sync::Mutex;

/// How many failures are free, and the lockouts after them.
#[derive(Debug, Clone, Copy)]
pub struct Policy {
    /// Failures allowed before the first lockout.
    pub free: u32,
    /// The first lockout, seconds.
    pub base_secs: u64,
    /// The longest lockout, seconds.
    pub max_secs: u64,
    /// Failures are forgotten after this long without one, seconds.
    pub forget_secs: u64,
}

impl Policy {
    /// Per account: 5 tries.
    pub const ACCOUNT: Self = Self {
        free: 5,
        base_secs: 30,
        max_secs: 3600,
        forget_secs: 24 * 3600,
    };
    /// Per client address: 20 tries (many people may share one).
    pub const ADDRESS: Self = Self {
        free: 20,
        base_secs: 30,
        max_secs: 3600,
        forget_secs: 24 * 3600,
    };
    /// Registrations per client address: 5 an hour.
    pub const REGISTER: Self = Self {
        free: 5,
        base_secs: 600,
        max_secs: 3600,
        forget_secs: 3600,
    };
}

#[derive(Debug, Clone, Copy, Default)]
struct Entry {
    failures: u32,
    locked_until: u64,
    last: u64,
}

/// Counts failures per key.
#[derive(Debug)]
pub struct Limiter {
    policy: Policy,
    entries: Mutex<HashMap<String, Entry>>,
}

/// Most keys kept before old ones are pruned.
const MAX_KEYS: usize = 100_000;

impl Limiter {
    /// A limiter with this policy.
    #[must_use]
    pub fn new(policy: Policy) -> Self {
        Self {
            policy,
            entries: Mutex::new(HashMap::new()),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, Entry>> {
        self.entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// `Err(seconds to wait)` while `key` is locked out.
    ///
    /// # Errors
    /// The seconds left, when locked.
    pub fn check(&self, key: &str, now: u64) -> Result<(), u64> {
        match self.lock().get(key) {
            Some(entry) if entry.locked_until > now => Err(entry.locked_until.saturating_sub(now)),
            _ => Ok(()),
        }
    }

    /// Count a failure for `key`; the lockout it now has, if any.
    pub fn fail(&self, key: &str, now: u64) -> Option<u64> {
        let policy = self.policy;
        let mut entries = self.lock();
        if entries.len() >= MAX_KEYS {
            entries.retain(|_, e| now.saturating_sub(e.last) < policy.forget_secs);
        }
        let entry = entries.entry(key.to_owned()).or_default();
        if now.saturating_sub(entry.last) >= policy.forget_secs {
            *entry = Entry::default();
        }
        entry.failures = entry.failures.saturating_add(1);
        entry.last = now;
        let over = entry.failures.checked_sub(policy.free)?;
        if over == 0 {
            return None;
        }
        let doubling = 1u64
            .checked_shl(over.saturating_sub(1).min(20))
            .unwrap_or(u64::MAX);
        let lock = policy
            .base_secs
            .saturating_mul(doubling)
            .min(policy.max_secs);
        entry.locked_until = now.saturating_add(lock);
        Some(lock)
    }

    /// Forget `key`'s failures (it signed in).
    pub fn succeed(&self, key: &str) {
        self.lock().remove(key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locks_out_after_the_free_tries_with_backoff() {
        let limiter = Limiter::new(Policy::ACCOUNT);
        for _ in 0..5 {
            assert_eq!(limiter.fail("a", 100), None);
            assert!(limiter.check("a", 100).is_ok());
        }
        assert_eq!(limiter.fail("a", 100), Some(30));
        assert_eq!(limiter.check("a", 110), Err(20));
        assert!(limiter.check("a", 130).is_ok());
        assert_eq!(limiter.fail("a", 130), Some(60));
        assert_eq!(limiter.fail("a", 200), Some(120));
        for _ in 0..20 {
            limiter.fail("a", 300);
        }
        assert_eq!(limiter.check("a", 300), Err(3600));
        // Other keys are untouched; success forgets.
        assert!(limiter.check("b", 300).is_ok());
        limiter.succeed("a");
        assert!(limiter.check("a", 300).is_ok());
    }

    #[test]
    fn old_failures_are_forgotten() {
        let limiter = Limiter::new(Policy::REGISTER);
        for _ in 0..5 {
            limiter.fail("ip", 0);
        }
        assert_eq!(limiter.fail("ip", 4000), None);
    }
}

//! Failed sign-ins, counted per client address and per account: after a
//! few free tries every further failure locks that key out for twice as
//! long as the last time (30 seconds, then a minute, … up to a cap).
//!
//! An attempt is counted before its password is checked
//! ([`Limiter::attempt`]): while attempts are under way they count against
//! the free tries, so many sent at once can't all be checked before the
//! first failure is recorded. Past the free tries only one attempt at a
//! time is let through.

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
    /// Per account, whatever the address: 5 tries, then at most 15
    /// minutes, so someone failing on purpose can't keep the owner out for
    /// long (the per-address limit is the stricter one).
    pub const ACCOUNT: Self = Self {
        free: 5,
        base_secs: 30,
        max_secs: 15 * 60,
        forget_secs: 24 * 3600,
    };
    /// Per client address, across accounts: 20 tries (many people may
    /// share one), then up to an hour.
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
    /// Attempts counted but not finished yet.
    pending: u32,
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

/// An attempt under way, counted against its key. Finish it with
/// [`failed`](Self::failed), [`succeeded`](Self::succeeded) or
/// [`passed`](Self::passed); dropped unfinished (an error, a request given
/// up while its password was being checked) it counts as a failure, so
/// giving up a request can't be used to try passwords for free.
#[derive(Debug)]
#[must_use = "an attempt counts until it is finished"]
pub struct Attempt<'a> {
    limiter: &'a Limiter,
    key: String,
    open: bool,
}

impl Attempt<'_> {
    /// The password (or code) was wrong; the lockout it now has, if any.
    #[must_use = "the lockout it now has"]
    pub fn failed(mut self, now: u64) -> Option<u64> {
        self.open = false;
        self.limiter.finish(&self.key, now, Outcome::Failed)
    }

    /// It was right: the key's failures are forgotten.
    pub fn succeeded(mut self) {
        self.open = false;
        self.limiter.finish(&self.key, 0, Outcome::Cleared);
    }

    /// It was right, but the key keeps its failures (an address, which
    /// others may share; a password still waiting for its TOTP code).
    pub fn passed(mut self) {
        self.open = false;
        self.limiter.finish(&self.key, 0, Outcome::Neither);
    }
}

impl Drop for Attempt<'_> {
    fn drop(&mut self) {
        if self.open {
            let _ = self
                .limiter
                .finish(&self.key, crate::now(), Outcome::Failed);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Outcome {
    Failed,
    Cleared,
    Neither,
}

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

    /// Start an attempt for `key`, counted at once.
    ///
    /// # Errors
    /// The seconds to wait: while locked out, or (a second) while as many
    /// attempts are under way as there are tries left.
    pub fn attempt(&self, key: &str, now: u64) -> Result<Attempt<'_>, u64> {
        let policy = self.policy;
        let mut entries = self.lock();
        if entries.len() >= MAX_KEYS {
            entries.retain(|_, e| e.pending > 0 || now.saturating_sub(e.last) < policy.forget_secs);
        }
        let entry = entries.entry(key.to_owned()).or_default();
        if entry.pending == 0 && now.saturating_sub(entry.last) >= policy.forget_secs {
            *entry = Entry::default();
        }
        if entry.locked_until > now {
            return Err(entry.locked_until.saturating_sub(now));
        }
        // Up to the free tries (and the one that locks) at once; after
        // them, one at a time.
        let busy = entry.failures.saturating_add(entry.pending) > policy.free;
        if entry.pending > 0 && busy {
            return Err(1);
        }
        entry.pending = entry.pending.saturating_add(1);
        entry.last = now;
        drop(entries);
        Ok(Attempt {
            limiter: self,
            key: key.to_owned(),
            open: true,
        })
    }

    /// Count `key` at once, whatever happens next (registrations).
    ///
    /// # Errors
    /// The seconds to wait while locked out.
    pub fn hit(&self, key: &str, now: u64) -> Result<(), u64> {
        let attempt = self.attempt(key, now)?;
        let _ = attempt.failed(now);
        Ok(())
    }

    fn finish(&self, key: &str, now: u64, outcome: Outcome) -> Option<u64> {
        let policy = self.policy;
        let mut entries = self.lock();
        let entry = entries.get_mut(key)?;
        entry.pending = entry.pending.saturating_sub(1);
        match outcome {
            Outcome::Neither => None,
            Outcome::Cleared => {
                entry.failures = 0;
                entry.locked_until = 0;
                None
            }
            Outcome::Failed => {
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
                entry.locked_until = entry.locked_until.max(now.saturating_add(lock));
                Some(lock)
            }
        }
    }

    /// Count a failure for `key` straight away; the lockout it now has.
    pub fn fail(&self, key: &str, now: u64) -> Option<u64> {
        let policy = self.policy;
        {
            let mut entries = self.lock();
            let entry = entries.entry(key.to_owned()).or_default();
            if entry.pending == 0 && now.saturating_sub(entry.last) >= policy.forget_secs {
                *entry = Entry::default();
            }
            entry.pending = entry.pending.saturating_add(1);
        }
        self.finish(key, now, Outcome::Failed)
    }

    /// Forget `key`'s failures (it signed in).
    pub fn succeed(&self, key: &str) {
        let mut entries = self.lock();
        if let Some(entry) = entries.get_mut(key) {
            entry.failures = 0;
            entry.locked_until = 0;
            if entry.pending == 0 {
                entries.remove(key);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locks_out_after_the_free_tries_with_backoff() {
        let limiter = Limiter::new(Policy::ADDRESS);
        for _ in 0..20 {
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
    fn an_account_is_locked_for_at_most_a_quarter_of_an_hour() {
        let limiter = Limiter::new(Policy::ACCOUNT);
        for _ in 0..40 {
            limiter.fail("account", 1000);
        }
        assert_eq!(limiter.check("account", 1000), Err(15 * 60));
    }

    #[test]
    fn old_failures_are_forgotten() {
        let limiter = Limiter::new(Policy::REGISTER);
        for _ in 0..5 {
            limiter.fail("ip", 0);
        }
        assert_eq!(limiter.fail("ip", 4000), None);
    }

    #[test]
    fn attempts_under_way_count_before_they_fail() {
        let limiter = Limiter::new(Policy::ACCOUNT);
        // Many at once: only the free tries and the one that locks start.
        let started: Vec<Attempt<'_>> = (0..20)
            .filter_map(|_| limiter.attempt("a", 100).ok())
            .collect();
        assert_eq!(started.len(), 6);
        assert_eq!(limiter.attempt("a", 100).err(), Some(1));
        let locks: Vec<Option<u64>> = started.into_iter().map(|a| a.failed(100)).collect();
        assert_eq!(locks.last().copied().flatten(), Some(30));
        assert_eq!(limiter.attempt("a", 100).err(), Some(30));
        // After the lock, one at a time.
        let one = limiter.attempt("a", 130).unwrap();
        assert_eq!(limiter.attempt("a", 130).err(), Some(1));
        assert_eq!(one.failed(130), Some(60));

        // A dropped attempt is a failure, a passed one nothing; a success
        // clears.
        let limiter = Limiter::new(Policy::ACCOUNT);
        for _ in 0..3 {
            let _ = limiter.attempt("b", 0).unwrap().failed(0);
        }
        drop(limiter.attempt("b", 0).unwrap());
        limiter.attempt("b", 0).unwrap().passed();
        for _ in 0..1 {
            let _ = limiter.attempt("b", 0).unwrap().failed(0);
        }
        // Five failures: the sixth try is still let through.
        limiter.attempt("b", 0).unwrap().succeeded();
        let again: Vec<Attempt<'_>> = (0..6)
            .filter_map(|_| limiter.attempt("b", 0).ok())
            .collect();
        assert_eq!(again.len(), 6);
    }

    #[test]
    fn a_hit_counts_at_once() {
        let limiter = Limiter::new(Policy::REGISTER);
        for _ in 0..6 {
            assert!(limiter.hit("ip", 0).is_ok());
        }
        assert!(limiter.hit("ip", 0).is_err());
    }
}

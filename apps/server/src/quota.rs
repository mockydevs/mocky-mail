//! What one user, or everyone together, may use: disk space per user, and
//! uploads being received at once.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// A user's disk use is measured again after this long.
const MEASURE_EVERY: Duration = Duration::from_secs(30);

/// Bytes in `dir` and everything under it (links not followed).
#[must_use]
pub fn dir_size(dir: &Path) -> u64 {
    let mut total: u64 = 0;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(next) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&next) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(meta) = std::fs::symlink_metadata(entry.path()) else {
                continue;
            };
            if meta.is_dir() {
                stack.push(entry.path());
            } else if meta.is_file() {
                total = total.saturating_add(meta.len());
            }
        }
    }
    total
}

/// One user's disk quota, with the last measurement.
#[derive(Debug)]
pub struct DiskQuota {
    limit: u64,
    measured: Mutex<Option<(Instant, u64)>>,
}

impl DiskQuota {
    /// A quota of `limit` bytes (0: none).
    #[must_use]
    pub const fn new(limit: u64) -> Self {
        Self {
            limit,
            measured: Mutex::new(None),
        }
    }

    /// The limit, bytes (0: none).
    #[must_use]
    pub const fn limit(&self) -> u64 {
        self.limit
    }

    /// Bytes used under `root`: measured now when `fresh`, otherwise at
    /// most [`MEASURE_EVERY`] ago.
    pub fn used(&self, root: &Path, fresh: bool) -> u64 {
        let mut measured = self
            .measured
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !fresh
            && let Some((at, bytes)) = *measured
            && at.elapsed() < MEASURE_EVERY
        {
            return bytes;
        }
        let bytes = dir_size(root);
        *measured = Some((Instant::now(), bytes));
        bytes
    }

    /// Bytes still free under `root` (`u64::MAX` with no limit).
    pub fn remaining(&self, root: &Path, fresh: bool) -> u64 {
        if self.limit == 0 {
            return u64::MAX;
        }
        self.limit.saturating_sub(self.used(root, fresh))
    }

    /// Whether `root` holds more than the limit (measured now).
    pub fn exceeded(&self, root: &Path) -> bool {
        self.limit != 0 && self.used(root, true) > self.limit
    }

    /// What to tell the user when it is full.
    #[must_use]
    pub fn full_message(&self) -> String {
        format!(
            "Your space on this server is full ({} MB). Remove some mail or files, or ask whoever runs it for more.",
            self.limit / (1024 * 1024)
        )
    }
}

/// Uploads being received: per session at once, and bytes for everyone.
#[derive(Debug)]
pub struct UploadGate {
    per_session: u32,
    max_bytes: u64,
    sessions: Mutex<HashMap<String, u32>>,
    bytes: AtomicU64,
}

/// One upload request being received; gives back what it took when
/// dropped.
#[derive(Debug)]
pub struct UploadTicket<'a> {
    gate: &'a UploadGate,
    session: String,
    bytes: u64,
}

impl UploadGate {
    /// At most `per_session` uploads at once per session, and `max_bytes`
    /// being received for everyone together.
    #[must_use]
    pub fn new(per_session: u32, max_bytes: u64) -> Self {
        Self {
            per_session,
            max_bytes,
            sessions: Mutex::new(HashMap::new()),
            bytes: AtomicU64::new(0),
        }
    }

    fn sessions(&self) -> std::sync::MutexGuard<'_, HashMap<String, u32>> {
        self.sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Start an upload for `session`; `None` when it already has as many
    /// under way as it may.
    pub fn enter(&self, session: &str) -> Option<UploadTicket<'_>> {
        let mut sessions = self.sessions();
        let count = sessions.entry(session.to_owned()).or_default();
        if *count >= self.per_session {
            return None;
        }
        *count = count.saturating_add(1);
        Some(UploadTicket {
            gate: self,
            session: session.to_owned(),
            bytes: 0,
        })
    }

    /// Bytes being received now, for everyone.
    #[must_use]
    pub fn in_flight(&self) -> u64 {
        self.bytes.load(Ordering::SeqCst)
    }
}

impl UploadTicket<'_> {
    /// Take `n` more bytes; `false` (nothing taken) when everyone's uploads
    /// together would pass the limit.
    pub fn take(&mut self, n: u64) -> bool {
        let max = self.gate.max_bytes;
        let taken = self
            .gate
            .bytes
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |now| {
                now.checked_add(n).filter(|total| *total <= max)
            })
            .is_ok();
        if taken {
            self.bytes = self.bytes.saturating_add(n);
        }
        taken
    }
}

impl Drop for UploadTicket<'_> {
    fn drop(&mut self) {
        let bytes = self.bytes;
        let _ = self
            .gate
            .bytes
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |now| {
                Some(now.saturating_sub(bytes))
            });
        let mut sessions = self.gate.sessions();
        if let Some(count) = sessions.get_mut(&self.session) {
            *count = count.saturating_sub(1);
            if *count == 0 {
                sessions.remove(&self.session);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uploads_are_limited_per_session_and_in_bytes() {
        let gate = UploadGate::new(2, 100);
        let mut one = gate.enter("s").unwrap();
        let two = gate.enter("s").unwrap();
        assert!(gate.enter("s").is_none());
        assert!(gate.enter("t").is_some());
        assert!(one.take(60));
        let mut other = gate.enter("t").unwrap();
        assert!(!other.take(50));
        assert!(other.take(40));
        assert_eq!(gate.in_flight(), 100);
        drop(one);
        assert_eq!(gate.in_flight(), 40);
        drop(two);
        assert!(gate.enter("s").is_some());
        drop(other);
        assert_eq!(gate.in_flight(), 0);
    }

    #[test]
    fn disk_use_is_measured_and_compared() {
        let dir = std::env::temp_dir().join(format!(
            "mocky-quota-test-{}",
            crate::crypto::hex_id().unwrap_or_default()
        ));
        let inner = dir.join("a").join("b");
        std::fs::create_dir_all(&inner).unwrap_or_default();
        std::fs::write(dir.join("one"), [0u8; 300]).unwrap_or_default();
        std::fs::write(inner.join("two"), [0u8; 200]).unwrap_or_default();
        assert_eq!(dir_size(&dir), 500);
        let quota = DiskQuota::new(400);
        assert!(quota.exceeded(&dir));
        assert_eq!(quota.remaining(&dir, true), 0);
        std::fs::remove_file(dir.join("one")).unwrap_or_default();
        // Measured a moment ago; fresh when asked.
        assert_eq!(quota.used(&dir, false), 500);
        assert_eq!(quota.remaining(&dir, true), 200);
        assert_eq!(DiskQuota::new(0).remaining(&dir, true), u64::MAX);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn uploads_started_at_once_stay_within_the_limits() {
        let gate = UploadGate::new(2, 1000);
        std::thread::scope(|scope| {
            let tries: Vec<_> = (0..16).map(|_| scope.spawn(|| gate.enter("s"))).collect();
            let mut tickets: Vec<UploadTicket<'_>> = tries
                .into_iter()
                .filter_map(|t| t.join().unwrap())
                .collect();
            assert_eq!(tickets.len(), 2);
            let taken = std::thread::scope(|inner| {
                let [one, two] = &mut tickets[..] else {
                    panic!("two tickets");
                };
                let a = inner.spawn(move || (0..100).filter(|_| one.take(10)).count());
                let b = inner.spawn(move || (0..100).filter(|_| two.take(10)).count());
                a.join().unwrap() + b.join().unwrap()
            });
            // Never more than the limit in flight, however they interleave.
            assert_eq!(taken, 100);
            assert_eq!(gate.in_flight(), 1000);
        });
        assert_eq!(gate.in_flight(), 0);
    }
}

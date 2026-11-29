//! Password hashing with Argon2id (PHC strings), off the async threads.

use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use argon2::{Algorithm, Argon2, Params, Version};

use std::sync::atomic::{AtomicUsize, Ordering};

use crate::crypto::random;

/// Shortest password accepted.
pub const MIN_LEN: usize = 10;
/// Longest password accepted (hashing very long input costs time).
pub const MAX_LEN: usize = 1024;

/// Why a password can't be used, in words for the person.
///
/// # Errors
/// The reason, when it is too short or too long.
pub fn check_new(password: &str) -> Result<(), &'static str> {
    let chars = password.chars().count();
    if chars < MIN_LEN {
        return Err("Use at least 10 characters for your password.");
    }
    if password.len() > MAX_LEN {
        return Err("That password is too long.");
    }
    Ok(())
}

fn hasher(memory_kib: u32) -> Result<Argon2<'static>, String> {
    let params = Params::new(memory_kib.max(8), 2, 1, None).map_err(|e| e.to_string())?;
    Ok(Argon2::new(Algorithm::Argon2id, Version::V0x13, params))
}

/// Hash a password (blocking; call from `spawn_blocking`).
///
/// # Errors
/// When there is no randomness for the salt.
pub fn hash(password: &str, memory_kib: u32) -> Result<String, String> {
    let salt_bytes = random::<16>().map_err(|e| e.to_string())?;
    let salt = SaltString::encode_b64(&salt_bytes).map_err(|e| e.to_string())?;
    hasher(memory_kib)?
        .hash_password(password.as_bytes(), &salt)
        .map(|h| h.to_string())
        .map_err(|e| e.to_string())
}

/// Whether `password` matches `stored` (blocking). The parameters come from
/// the stored hash, so raising the cost later still verifies old hashes.
#[must_use]
pub fn verify(password: &str, stored: &str) -> bool {
    let Ok(parsed) = PasswordHash::new(stored) else {
        return false;
    };
    Argon2::default()
        .verify_password(password.as_bytes(), &parsed)
        .is_ok()
}

/// Password hashes being worked on right now (for tests and the log).
static RUNNING: AtomicUsize = AtomicUsize::new(0);

/// How many password hashes are being worked on right now.
#[must_use]
pub fn running() -> usize {
    RUNNING.load(Ordering::SeqCst)
}

/// Run `work` on a blocking thread, holding `turn` (a semaphore permit)
/// until it is done: the turn goes back when the hashing ends, not when
/// the request that asked for it goes away.
async fn blocking<T: Send + 'static>(
    turn: impl Send + 'static,
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, String> {
    tokio::task::spawn_blocking(move || {
        RUNNING.fetch_add(1, Ordering::SeqCst);
        let out = work();
        RUNNING.fetch_sub(1, Ordering::SeqCst);
        drop(turn);
        out
    })
    .await
    .map_err(|e| e.to_string())
}

/// Hash on a blocking thread, holding `turn` until it is done.
///
/// # Errors
/// As [`hash`].
pub async fn hash_async(
    password: String,
    memory_kib: u32,
    turn: impl Send + 'static,
) -> Result<String, String> {
    blocking(turn, move || hash(&password, memory_kib)).await?
}

/// Verify on a blocking thread, holding `turn` until it is done. For an
/// address with no account, pass the server's [`dummy`] hash (made at
/// start-up with the same cost) and ignore the answer: the check then
/// takes as long as a real one.
pub async fn verify_async(password: String, stored: String, turn: impl Send + 'static) -> bool {
    blocking(turn, move || verify(&password, &stored))
        .await
        .unwrap_or(false)
}

/// A hash of a random password, to check unknown addresses against.
///
/// # Errors
/// As [`hash`].
pub fn dummy(memory_kib: u32) -> Result<String, String> {
    let secret = crate::crypto::token().map_err(|e| e.to_string())?;
    hash(&secret, memory_kib)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hashes_verify_and_differ() {
        let one = hash("correct horse battery", 64).unwrap();
        let two = hash("correct horse battery", 64).unwrap();
        assert!(one.starts_with("$argon2id$v=19$m=64,t=2,p=1$"));
        assert_ne!(one, two);
        assert!(verify("correct horse battery", &one));
        assert!(!verify("correct horse batterY", &one));
        assert!(!verify("anything", "not a hash"));
    }

    #[test]
    fn the_dummy_hash_costs_what_a_real_one_does() {
        let dummy = dummy(64).unwrap();
        // Same algorithm and parameters as a real hash, so checking it
        // takes as long.
        assert!(dummy.starts_with("$argon2id$v=19$m=64,t=2,p=1$"));
        assert!(!verify("", &dummy));
        assert!(!verify("not the password", &dummy));
    }

    #[test]
    fn new_passwords_have_a_minimum_length() {
        assert!(check_new("short").is_err());
        assert!(check_new("long enough!").is_ok());
        assert!(check_new(&"x".repeat(MAX_LEN + 1)).is_err());
    }
}

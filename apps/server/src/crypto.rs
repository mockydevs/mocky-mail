//! Keys, encryption and random tokens.
//!
//! Every user has a random 256-bit data key. It is stored only wrapped
//! (AES-256-GCM) with the server's master key, with the user's id as
//! associated data, so a wrapped key copied onto another user's row does
//! not open. The data key encrypts that user's secrets (account passwords,
//! OAuth refresh tokens, the security vault key, the TOTP secret).

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use ring::aead::{AES_256_GCM, Aad, LessSafeKey, NONCE_LEN, Nonce, UnboundKey};
use ring::rand::{SecureRandom, SystemRandom};

/// What wrapping a data key binds it to, before the user id.
const WRAP_CONTEXT: &[u8] = b"mocky-mail-server data key v1\0";

/// Why something couldn't be encrypted or decrypted. Says nothing about
/// the key or the data.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CryptoError;

impl std::fmt::Display for CryptoError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the data couldn't be decrypted (wrong key, or damaged)")
    }
}

impl std::error::Error for CryptoError {}

/// The server's master key (`MOCKY_SERVER_MASTER_KEY`): 32 bytes.
#[derive(Clone)]
pub struct MasterKey([u8; 32]);

impl std::fmt::Debug for MasterKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("MasterKey(…)")
    }
}

impl MasterKey {
    /// From its base64 form (standard or URL-safe alphabet).
    ///
    /// # Errors
    /// When it isn't base64 of exactly 32 bytes.
    pub fn from_base64(text: &str) -> Result<Self, String> {
        let bytes = STANDARD
            .decode(text.trim())
            .or_else(|_| URL_SAFE_NO_PAD.decode(text.trim().trim_end_matches('=')))
            .map_err(|_| "MOCKY_SERVER_MASTER_KEY must be base64".to_owned())?;
        let key: [u8; 32] = bytes
            .try_into()
            .map_err(|_| "MOCKY_SERVER_MASTER_KEY must be 32 bytes (44 base64 characters)")?;
        Ok(Self(key))
    }

    /// A new random key, as base64 (`generate-master-key`).
    ///
    /// # Errors
    /// When the system has no randomness to give.
    pub fn generate_base64() -> Result<String, CryptoError> {
        Ok(STANDARD.encode(random::<32>()?))
    }

    /// For tests: a key made of one repeated byte.
    #[must_use]
    pub const fn repeated(byte: u8) -> Self {
        Self([byte; 32])
    }

    /// Wrap a user's data key.
    ///
    /// # Errors
    /// When there is no randomness for the nonce.
    pub fn wrap(&self, user_id: &str, data_key: &DataKey) -> Result<Vec<u8>, CryptoError> {
        seal(&self.0, &wrap_aad(user_id), &data_key.0)
    }

    /// Unwrap a user's data key.
    ///
    /// # Errors
    /// The wrong master key, another user's wrapped key, or damage.
    pub fn unwrap_key(&self, user_id: &str, wrapped: &[u8]) -> Result<DataKey, CryptoError> {
        let bytes = open(&self.0, &wrap_aad(user_id), wrapped)?;
        let key: [u8; 32] = bytes.try_into().map_err(|_| CryptoError)?;
        Ok(DataKey(key))
    }
}

fn wrap_aad(user_id: &str) -> Vec<u8> {
    let mut aad = WRAP_CONTEXT.to_vec();
    aad.extend_from_slice(user_id.as_bytes());
    aad
}

/// One user's data key, in memory only while their mail runs.
#[derive(Clone)]
pub struct DataKey([u8; 32]);

impl std::fmt::Debug for DataKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("DataKey(…)")
    }
}

impl DataKey {
    /// A new random key.
    ///
    /// # Errors
    /// When the system has no randomness to give.
    pub fn generate() -> Result<Self, CryptoError> {
        Ok(Self(random::<32>()?))
    }

    /// Encrypt `plaintext`, bound to `aad`.
    ///
    /// # Errors
    /// When there is no randomness for the nonce.
    pub fn seal(&self, aad: &[u8], plaintext: &[u8]) -> Result<Vec<u8>, CryptoError> {
        seal(&self.0, aad, plaintext)
    }

    /// Decrypt what [`DataKey::seal`] made with the same `aad`.
    ///
    /// # Errors
    /// The wrong key or associated data, or damage.
    pub fn open(&self, aad: &[u8], sealed: &[u8]) -> Result<Vec<u8>, CryptoError> {
        open(&self.0, aad, sealed)
    }
}

/// AES-256-GCM: a random 96-bit nonce, then the ciphertext and tag.
fn seal(key: &[u8; 32], aad: &[u8], plaintext: &[u8]) -> Result<Vec<u8>, CryptoError> {
    let key = LessSafeKey::new(UnboundKey::new(&AES_256_GCM, key).map_err(|_| CryptoError)?);
    let nonce_bytes = random::<NONCE_LEN>()?;
    let mut sealed = plaintext.to_vec();
    key.seal_in_place_append_tag(
        Nonce::assume_unique_for_key(nonce_bytes),
        Aad::from(aad),
        &mut sealed,
    )
    .map_err(|_| CryptoError)?;
    let mut out = nonce_bytes.to_vec();
    out.extend_from_slice(&sealed);
    Ok(out)
}

fn open(key: &[u8; 32], aad: &[u8], sealed: &[u8]) -> Result<Vec<u8>, CryptoError> {
    let key = LessSafeKey::new(UnboundKey::new(&AES_256_GCM, key).map_err(|_| CryptoError)?);
    if sealed.len() < NONCE_LEN {
        return Err(CryptoError);
    }
    let (nonce, body) = sealed.split_at(NONCE_LEN);
    let nonce = Nonce::try_assume_unique_for_key(nonce).map_err(|_| CryptoError)?;
    let mut body = body.to_vec();
    let plain = key
        .open_in_place(nonce, Aad::from(aad), &mut body)
        .map_err(|_| CryptoError)?;
    Ok(plain.to_vec())
}

/// `N` random bytes from the system.
///
/// # Errors
/// When the system has no randomness to give.
pub fn random<const N: usize>() -> Result<[u8; N], CryptoError> {
    let mut bytes = [0u8; N];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| CryptoError)?;
    Ok(bytes)
}

/// A random 256-bit token, URL-safe base64 (session ids, CSRF tokens,
/// download tokens).
///
/// # Errors
/// When the system has no randomness to give.
pub fn token() -> Result<String, CryptoError> {
    Ok(URL_SAFE_NO_PAD.encode(random::<32>()?))
}

/// A random 128-bit id as 32 hex characters (users, uploads).
///
/// # Errors
/// When the system has no randomness to give.
pub fn hex_id() -> Result<String, CryptoError> {
    Ok(hex(&random::<16>()?))
}

/// SHA-256 as hex: how session ids, invitation codes and recovery codes
/// are stored, so the database alone can't be used to sign in.
#[must_use]
pub fn sha256_hex(text: &str) -> String {
    hex(ring::digest::digest(&ring::digest::SHA256, text.as_bytes()).as_ref())
}

/// Lowercase hex.
#[must_use]
pub fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len().saturating_mul(2));
    for byte in bytes {
        for nibble in [byte >> 4, byte & 0x0f] {
            out.push(char::from(
                DIGITS.get(usize::from(nibble)).copied().unwrap_or(b'0'),
            ));
        }
    }
    out
}

/// Compare two secrets in constant time.
#[must_use]
pub fn same(a: &str, b: &str) -> bool {
    a.len() == b.len()
        && a.bytes()
            .zip(b.bytes())
            .fold(0u8, |acc, (x, y)| acc | (x ^ y))
            == 0
}

/// Base64 (standard) for storing blobs as text.
#[must_use]
pub fn b64(bytes: &[u8]) -> String {
    STANDARD.encode(bytes)
}

/// The reverse of [`b64`].
///
/// # Errors
/// When it isn't base64.
pub fn unb64(text: &str) -> Result<Vec<u8>, CryptoError> {
    STANDARD.decode(text).map_err(|_| CryptoError)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_data_key_unwraps_only_with_its_master_key_and_user() {
        let master = MasterKey::repeated(7);
        let key = DataKey::generate().unwrap();
        let wrapped = master.wrap("user-a", &key).unwrap();
        let back = master.unwrap_key("user-a", &wrapped).unwrap();
        assert_eq!(back.0, key.0);
        assert_eq!(
            MasterKey::repeated(8).unwrap_key("user-a", &wrapped).err(),
            Some(CryptoError)
        );
        assert_eq!(
            master.unwrap_key("user-b", &wrapped).err(),
            Some(CryptoError)
        );
        let mut damaged = wrapped;
        damaged[20] ^= 1;
        assert!(master.unwrap_key("user-a", &damaged).is_err());
        assert!(master.unwrap_key("user-a", &[1, 2, 3]).is_err());
    }

    #[test]
    fn sealing_uses_a_fresh_nonce_and_checks_the_associated_data() {
        let key = DataKey::generate().unwrap();
        let one = key.seal(b"ctx", b"secret").unwrap();
        let two = key.seal(b"ctx", b"secret").unwrap();
        assert_ne!(one, two);
        assert!(!one.windows(6).any(|w| w == b"secret"));
        assert_eq!(key.open(b"ctx", &one).unwrap(), b"secret");
        assert!(key.open(b"other", &one).is_err());
    }

    #[test]
    fn master_keys_are_32_bytes_of_base64() {
        let text = MasterKey::generate_base64().unwrap();
        assert!(MasterKey::from_base64(&text).is_ok());
        assert!(MasterKey::from_base64("AAAA").is_err());
        assert!(MasterKey::from_base64("not base64!").is_err());
        assert_eq!(format!("{:?}", MasterKey::repeated(1)), "MasterKey(…)");
    }

    #[test]
    fn tokens_and_hashes() {
        assert_eq!(token().unwrap().len(), 43);
        assert_ne!(token().unwrap(), token().unwrap());
        assert_eq!(hex_id().unwrap().len(), 32);
        assert_eq!(
            sha256_hex("abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert!(same("abc", "abc"));
        assert!(!same("abc", "abd"));
        assert!(!same("abc", "ab"));
    }
}

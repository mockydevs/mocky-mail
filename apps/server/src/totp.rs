//! Time-based one-time passwords (RFC 6238: HMAC-SHA1, 30-second steps,
//! 6 digits), as authenticator apps make them, and recovery codes.

use ring::hmac;

use crate::crypto::{CryptoError, random, sha256_hex};

/// Seconds per code.
const STEP: u64 = 30;
/// Digits per code.
const DIGITS: u32 = 6;
/// 10 to the power of [`DIGITS`].
const MODULUS: u32 = 1_000_000;
/// Recovery codes made at enrolment.
pub const RECOVERY_CODES: usize = 10;

/// The RFC 4648 base32 alphabet (authenticator apps take secrets in it).
const BASE32: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";

/// A new random secret (160 bits, as RFC 4226 recommends).
///
/// # Errors
/// When the system has no randomness to give.
pub fn new_secret() -> Result<Vec<u8>, CryptoError> {
    Ok(random::<20>()?.to_vec())
}

/// Base32 without padding.
#[must_use]
pub fn base32(bytes: &[u8]) -> String {
    let mut out = String::new();
    let mut buffer: u32 = 0;
    let mut bits: u32 = 0;
    for &byte in bytes {
        buffer = (buffer << 8) | u32::from(byte);
        bits = bits.saturating_add(8);
        while bits >= 5 {
            bits = bits.saturating_sub(5);
            let index = (buffer >> bits) & 31;
            out.push(char::from(
                BASE32.get(index as usize).copied().unwrap_or(b'A'),
            ));
        }
        buffer &= (1u32 << bits).saturating_sub(1);
    }
    if bits > 0 {
        let index = (buffer << 5u32.saturating_sub(bits)) & 31;
        out.push(char::from(
            BASE32.get(index as usize).copied().unwrap_or(b'A'),
        ));
    }
    out
}

/// The code for one time step.
#[must_use]
pub fn code_for_step(secret: &[u8], step: u64) -> u32 {
    let key = hmac::Key::new(hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, secret);
    let tag = hmac::sign(&key, &step.to_be_bytes());
    let digest = tag.as_ref();
    let offset = usize::from(digest.last().copied().unwrap_or(0) & 0x0f);
    let word = digest
        .get(offset..offset.saturating_add(4))
        .and_then(|b| <[u8; 4]>::try_from(b).ok())
        .map_or(0, u32::from_be_bytes)
        & 0x7fff_ffff;
    word.checked_rem(MODULUS).unwrap_or(0)
}

/// The step a code typed at `now` matches, allowing one step either side
/// for clock drift; `None` when it matches none.
#[must_use]
pub fn matching_step(secret: &[u8], typed: &str, now: u64) -> Option<u64> {
    let digits: String = typed.chars().filter(|c| !c.is_whitespace()).collect();
    if digits.len() != DIGITS as usize || !digits.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let wanted: u32 = digits.parse().ok()?;
    let current = now / STEP;
    [
        current.saturating_sub(1),
        current,
        current.saturating_add(1),
    ]
    .into_iter()
    .find(|&step| code_for_step(secret, step) == wanted)
}

/// The `otpauth://` address an authenticator app scans.
#[must_use]
pub fn otpauth_uri(secret: &[u8], email: &str) -> String {
    let encode = |text: &str| {
        url::form_urlencoded::byte_serialize(text.as_bytes())
            .collect::<String>()
            .replace('+', "%20")
    };
    format!(
        "otpauth://totp/{}:{}?secret={}&issuer={}&algorithm=SHA1&digits={DIGITS}&period={STEP}",
        encode("Mocky Mail"),
        encode(email),
        base32(secret),
        encode("Mocky Mail"),
    )
}

/// That address as a QR code, an SVG image.
#[must_use]
pub fn qr_svg(uri: &str) -> Option<String> {
    let code = qrcode::QrCode::new(uri.as_bytes()).ok()?;
    Some(
        code.render::<qrcode::render::svg::Color<'_>>()
            .min_dimensions(200, 200)
            .quiet_zone(true)
            .build(),
    )
}

/// New recovery codes (80 bits each, `xxxx-xxxx-xxxx-xxxx`), to show once.
///
/// # Errors
/// When the system has no randomness to give.
pub fn recovery_codes() -> Result<Vec<String>, CryptoError> {
    (0..RECOVERY_CODES)
        .map(|_| {
            let text = base32(&random::<10>()?).to_ascii_lowercase();
            let groups: Vec<String> = text
                .as_bytes()
                .chunks(4)
                .map(|c| String::from_utf8_lossy(c).into_owned())
                .collect();
            Ok(groups.join("-"))
        })
        .collect()
}

/// How a recovery code is stored: hashed, ignoring case, spaces and dashes.
#[must_use]
pub fn recovery_hash(code: &str) -> String {
    let normal: String = code
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect();
    sha256_hex(&normal)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc_6238_test_vectors() {
        // RFC 6238 appendix B (SHA-1), last 6 of the 8 digits.
        let secret = b"12345678901234567890";
        for (time, code) in [
            (59u64, 287_082u32),
            (1_111_111_109, 81_804),
            (1_111_111_111, 50_471),
            (1_234_567_890, 5_924),
            (2_000_000_000, 279_037),
        ] {
            assert_eq!(code_for_step(secret, time / 30), code, "{time}");
        }
        assert_eq!(matching_step(secret, "287082", 59), Some(1));
        assert_eq!(matching_step(secret, "287 082", 70), Some(1));
        assert_eq!(matching_step(secret, "287082", 59 + 90), None);
        assert_eq!(matching_step(secret, "28708", 59), None);
        assert_eq!(matching_step(secret, "abcdef", 59), None);
    }

    #[test]
    fn base32_matches_rfc_4648() {
        assert_eq!(base32(b""), "");
        assert_eq!(base32(b"f"), "MY");
        assert_eq!(base32(b"fo"), "MZXQ");
        assert_eq!(base32(b"foo"), "MZXW6");
        assert_eq!(base32(b"foob"), "MZXW6YQ");
        assert_eq!(base32(b"fooba"), "MZXW6YTB");
        assert_eq!(base32(b"foobar"), "MZXW6YTBOI");
    }

    #[test]
    fn enrolment_gives_an_address_a_qr_code_and_recovery_codes() {
        let secret = new_secret().unwrap();
        let uri = otpauth_uri(&secret, "a b@example.com");
        assert!(uri.starts_with("otpauth://totp/Mocky%20Mail:a%20b%40example.com?secret="));
        assert!(uri.contains("&issuer=Mocky%20Mail"));
        assert!(qr_svg(&uri).unwrap().starts_with("<?xml"));
        let codes = recovery_codes().unwrap();
        assert_eq!(codes.len(), RECOVERY_CODES);
        assert_eq!(codes[0].len(), 19);
        assert_eq!(
            recovery_hash(&codes[0].to_uppercase().replace('-', " ")),
            recovery_hash(&codes[0])
        );
    }
}

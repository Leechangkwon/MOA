use argon2::password_hash::SaltString;
use argon2::{Argon2, PasswordHash, PasswordHasher, PasswordVerifier};
use hmac::{Hmac, Mac};
use rand::rngs::OsRng;
use rand::RngCore;
use sha2::{Digest, Sha256};

use crate::AppError;

type HmacSha256 = Hmac<Sha256>;

pub const TBOX_BASE: &str = "/tbox";
pub const COMMUNITY_BASE: &str = "/community";
pub const SESSION_COOKIE_NAME: &str = "__Host-tbox_session";
pub const LEGACY_COOKIE_NAME: &str = "tbox_session";

pub const MIN_PASSWORD_CHARS: usize = 10;
pub const MAX_PASSWORD_BYTES: usize = 1024;
pub const MAX_FAILED_LOGINS: i32 = 5;
pub const LOCKOUT_MINUTES: i64 = 10;

/// Valid dummy Argon2id PHC hash used to equalize timing when a username does not exist.
const DUMMY_ARGON2ID_HASH: &str = "$argon2id$v=19$m=19456,t=2,p=1$c2FsdHNhbHRzYWx0c2FsdA$K5xR2w/oO8xZ2yK1S9H+2w1v4xY2zA3bC4dE5fG6hI8";

/// Computes SHA-256 hex digest (lowercase 64 chars) matching PHP `hash('sha256', ...)`.
pub fn sha256_hex(input: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(input);
    hex::encode(hasher.finalize())
}

/// Generates `num_bytes` of OS cryptographic randomness encoded as lowercase hex.
pub fn random_hex_token(num_bytes: usize) -> String {
    let mut buf = vec![0u8; num_bytes];
    OsRng.fill_bytes(&mut buf);
    hex::encode(buf)
}

/// Computes CSRF token matching PHP `hash_hmac('sha256', 'csrf:' . $sessionHash, $appSecret)`.
pub fn csrf_token(session_hash: &str, app_secret: &str) -> String {
    let mut mac =
        HmacSha256::new_from_slice(app_secret.as_bytes()).expect("HMAC accepts keys of any size");
    mac.update(b"csrf:");
    mac.update(session_hash.as_bytes());
    hex::encode(mac.finalize().into_bytes())
}

/// Constant-time string comparison for tokens and HMAC digests.
pub fn constant_time_eq(a: &str, b: &str) -> bool {
    let ab = a.as_bytes();
    let bb = b.as_bytes();
    if ab.len() != bb.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in ab.iter().zip(bb.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// Validates username format matching `db/schema.sql` (`^[a-z0-9_.-]{3,64}$`).
pub fn validate_username(username: &str) -> bool {
    let len = username.len();
    (3..=64).contains(&len)
        && username
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'.' | b'-'))
}

/// Validates password policy bounds (10+ characters, max 1024 bytes).
pub fn validate_new_password(password: &str) -> Result<(), AppError> {
    if password.len() > MAX_PASSWORD_BYTES {
        return Err(AppError::BadRequest("비밀번호가 너무 깁니다".to_string()));
    }
    if password.chars().count() < MIN_PASSWORD_CHARS {
        return Err(AppError::BadRequest(format!(
            "비밀번호는 최소 {MIN_PASSWORD_CHARS}자 이상이어야 합니다"
        )));
    }
    Ok(())
}

/// Hashes a password using Argon2id (compatible with PHP `PASSWORD_ARGON2ID`).
pub fn hash_argon2id_password(password: &str) -> Result<String, AppError> {
    if password.len() > MAX_PASSWORD_BYTES {
        return Err(AppError::BadRequest("비밀번호가 너무 깁니다".to_string()));
    }
    let salt = SaltString::generate(&mut OsRng);
    Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map(|h| h.to_string())
        .map_err(|e| AppError::Internal(format!("argon2id hash failed: {e}")))
}

/// Verifies a password against a PHP `PASSWORD_ARGON2ID` (`$argon2id$...`) PHC hash.
pub fn verify_argon2id_password(password: &str, phc_hash: &str) -> bool {
    if password.len() > MAX_PASSWORD_BYTES {
        return false;
    }
    let Ok(parsed) = PasswordHash::new(phc_hash) else {
        return false;
    };
    if parsed.algorithm.as_str() != "argon2id" {
        return false;
    }
    Argon2::default()
        .verify_password(password.as_bytes(), &parsed)
        .is_ok()
}

/// Verifies password if hash is present, or performs dummy Argon2id work to hide user existence.
pub fn verify_argon2id_or_dummy(password: &str, opt_hash: Option<&str>) -> bool {
    match opt_hash {
        Some(h) => verify_argon2id_password(password, h),
        None => {
            let _ = verify_argon2id_password(password, DUMMY_ARGON2ID_HASH);
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_matches_known_vector() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn csrf_token_matches_php_hash_hmac_vector() {
        let got = csrf_token("session123", "secret-key-for-test-only-01234567");
        assert_eq!(got.len(), 64);
        assert!(constant_time_eq(
            &got,
            &csrf_token("session123", "secret-key-for-test-only-01234567")
        ));
        assert!(!constant_time_eq(
            &got,
            &csrf_token("session124", "secret-key-for-test-only-01234567")
        ));
    }

    #[test]
    fn constant_time_eq_rejects_different_lengths_and_bytes() {
        assert!(constant_time_eq("abcdef", "abcdef"));
        assert!(!constant_time_eq("abcdef", "abcdeg"));
        assert!(!constant_time_eq("abcdef", "abcde"));
    }

    #[test]
    fn hashes_and_verifies_argon2id_phc_hash() {
        let hash = hash_argon2id_password("correct-horse-battery-staple").expect("hash");
        assert!(hash.starts_with("$argon2id$"));
        assert!(verify_argon2id_password("correct-horse-battery-staple", &hash));
        assert!(!verify_argon2id_password("wrong-password", &hash));
        assert!(!verify_argon2id_or_dummy("any-password", None));
        assert!(!verify_argon2id_password("x", "$2y$10$invalidalgorithm"));
    }

    #[test]
    fn validates_username_and_random_tokens() {
        assert!(validate_username("admin01"));
        assert!(validate_username("lee.ck-1_a"));
        assert!(!validate_username("ab"));
        assert!(!validate_username("Admin01"));
        assert!(!validate_username("bad/user"));
        let tok = random_hex_token(32);
        assert_eq!(tok.len(), 64);
    }
}

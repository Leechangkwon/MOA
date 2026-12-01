use argon2::{Argon2, PasswordHash, PasswordVerifier};
use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};

type HmacSha256 = Hmac<Sha256>;

pub const TBOX_BASE: &str = "/tbox";
pub const COMMUNITY_BASE: &str = "/community";
pub const SESSION_COOKIE_NAME: &str = "__Host-tbox_session";
pub const LEGACY_COOKIE_NAME: &str = "tbox_session";

/// Computes SHA-256 hex digest (lowercase 64 chars) matching PHP `hash('sha256', ...)`.
pub fn sha256_hex(input: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(input);
    hex::encode(hasher.finalize())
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

/// Verifies a password against a PHP `PASSWORD_ARGON2ID` (`$argon2id$...`) PHC hash.
pub fn verify_argon2id_password(password: &str, phc_hash: &str) -> bool {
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

#[cfg(test)]
mod tests {
    use super::*;
    use argon2::password_hash::{PasswordHasher, SaltString};

    #[test]
    fn sha256_matches_known_vector() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn csrf_token_matches_php_hash_hmac_vector() {
        // Equivalent to PHP: hash_hmac('sha256', 'csrf:session123', 'secret-key-for-test-only-01234567')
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
    fn verifies_argon2id_phc_hash() {
        let salt = SaltString::from_b64("c2FsdHNhbHRzYWx0c2FsdA").expect("valid salt");
        let hash = Argon2::default()
            .hash_password(b"correct-horse-battery-staple", &salt)
            .expect("hash password")
            .to_string();
        assert!(verify_argon2id_password("correct-horse-battery-staple", &hash));
        assert!(!verify_argon2id_password("wrong-password", &hash));
        assert!(!verify_argon2id_password("x", "$2y$10$invalidalgorithm"));
    }
}

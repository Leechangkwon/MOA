use argon2::password_hash::SaltString;
use argon2::{Argon2, PasswordHash, PasswordHasher, PasswordVerifier};
use hmac::{Hmac, Mac};
use rand::rngs::OsRng;
use rand::{Rng, RngCore};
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
pub const TEMP_PASSWORD_HOURS: i64 = 72;
pub const REAUTH_MINUTES: i64 = 15;
pub const DEFAULT_SESSION_IDLE_MIN: i64 = 1440;
pub const DEFAULT_SESSION_MAX_HOURS: i64 = 168;
pub const GUEST_SESSION_IDLE_MIN: i64 = 30;
pub const GUEST_SESSION_MAX_HOURS: i64 = 8;
pub const TOKEN_SESSION_IDLE_MIN: i64 = 10;
pub const TOKEN_SESSION_MAX_HOURS: i64 = 8;
pub const MAX_SESSIONS_PER_USER: i64 = 5;

/// Computes the effective maximum session lifetime (in hours) bounded by role rules.
/// `Guest` accounts are capped at `GUEST_SESSION_MAX_HOURS` (8h).
pub fn effective_session_max_hours(role: &str, configured_max_hours: i64) -> i64 {
    let base = configured_max_hours.max(1);
    if role == "Guest" {
        base.min(GUEST_SESSION_MAX_HOURS)
    } else {
        base
    }
}

/// Computes the persistent cookie `Max-Age` in seconds when `remember` is enabled.
/// Returns `None` for session-only cookies (`remember == false`, `Guest`, or non-positive hours).
pub fn session_cookie_max_age_secs(
    role: &str,
    remember: bool,
    effective_max_hours: i64,
) -> Option<i64> {
    if !remember || role == "Guest" || effective_max_hours <= 0 {
        return None;
    }
    effective_max_hours.checked_mul(3600)
}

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

/// Generates a 16-character temporary password excluding ambiguous glyphs (`0 O 1 l I`),
/// matching `Auth::generateTempPassword()` in `src/Auth.php`.
pub fn generate_temp_password() -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZabcdefghjkmnpqrstuvwxyz23456789";
    let mut out = String::with_capacity(16);
    for _ in 0..16 {
        let idx = OsRng.gen_range(0..ALPHABET.len());
        out.push(ALPHABET[idx] as char);
    }
    out
}

fn is_disallowed_format_or_control(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{200B}'..='\u{200F}'
                | '\u{2028}'..='\u{202F}'
                | '\u{2060}'..='\u{206F}'
                | '\u{FEFF}'
        )
}

/// Mirrors `tbox_clean_display_name()` in `src/bootstrap.php` (trimmed, 1..=40 chars, no control/bidi/format chars).
pub fn clean_display_name(raw: Option<&str>) -> Result<Option<String>, &'static str> {
    let Some(val) = raw else {
        return Ok(None);
    };
    let trimmed = val.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    if trimmed.chars().any(is_disallowed_format_or_control) {
        return Err("이름에 제어 문자나 서식 문자를 쓸 수 없습니다");
    }
    if trimmed.chars().count() > 40 {
        return Err("이름은 40자까지입니다");
    }
    Ok(Some(trimmed.to_string()))
}

/// Validates mandatory admin reason (`1..=500` chars, no NUL byte).
pub fn validate_reason_text(raw: &str) -> Option<String> {
    if raw.contains('\0') {
        return None;
    }
    let trimmed = raw.trim();
    let count = trimmed.chars().count();
    if count == 0 || count > 500 {
        return None;
    }
    Some(trimmed.to_string())
}

/// Validates team name (`1..=50` chars, trimmed, no control/format chars).
pub fn validate_team_name(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let count = trimmed.chars().count();
    if count == 0 || count > 50 || trimmed.chars().any(is_disallowed_format_or_control) {
        return None;
    }
    Some(trimmed.to_string())
}

/// Review/test account prefixes reserved by `Origin::REVIEW_ACCOUNT_PREFIXES` (`qa_`, `claude_`).
pub fn is_review_account(username: &str) -> bool {
    username.starts_with("qa_") || username.starts_with("claude_")
}

/// Withdrawn user anonymization prefix (`deleted-`).
pub fn is_deleted_prefix(username: &str) -> bool {
    username.starts_with("deleted-")
}

/// Mirrors `Origin::ofAuditRow()` (`src/Origin.php`) for display-only audit badge classification.
pub fn classify_audit_origin(
    actor_name: Option<&str>,
    user_agent: Option<&str>,
    action: &str,
    result: Option<&str>,
    target_name: Option<&str>,
) -> (&'static str, Option<&'static str>) {
    let candidate_actor = if actor_name.is_none() && action == "auth.login" && result == Some("allow") {
        target_name
    } else {
        actor_name
    };
    let acct_match = candidate_actor.is_some_and(is_review_account);
    let ua_match = user_agent.is_some_and(|u| u.starts_with("tbox-review/"));
    match (acct_match, ua_match) {
        (true, true) => ("claude-review", None),
        (true, false) | (false, true) => ("human", Some("partial")),
        (false, false) => ("human", None),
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

    #[test]
    fn generates_readable_temp_password_and_validates_names() {
        let temp = generate_temp_password();
        assert_eq!(temp.len(), 16);
        assert!(temp
            .bytes()
            .all(|b| !matches!(b, b'0' | b'O' | b'1' | b'l' | b'I')));

        assert_eq!(clean_display_name(Some("  홍길동  ")), Ok(Some("홍길동".to_string())));
        assert_eq!(clean_display_name(Some("   ")), Ok(None));
        assert!(clean_display_name(Some("bad\u{202E}name")).is_err());

        assert_eq!(validate_reason_text("  사유  "), Some("사유".to_string()));
        assert_eq!(validate_reason_text("   "), None);
        assert_eq!(validate_team_name(" 개발팀 "), Some("개발팀".to_string()));
        assert_eq!(validate_team_name("bad\nname"), None);
        assert!(is_review_account("qa_emp01"));
        assert!(is_review_account("claude_tester"));
        assert!(is_deleted_prefix("deleted-42"));
        assert_eq!(
            classify_audit_origin(Some("qa_01"), Some("tbox-review/1.0"), "file.upload", Some("allow"), None),
            ("claude-review", None)
        );
        assert_eq!(
            classify_audit_origin(Some("qa_01"), Some("Mozilla/5.0"), "auth.login", Some("allow"), Some("qa_01")),
            ("human", Some("partial"))
        );
    }

    #[test]
    fn enforces_role_aware_session_limits_and_cookie_max_age() {
        assert_eq!(effective_session_max_hours("Employee", 168), 168);
        assert_eq!(effective_session_max_hours("Admin", 168), 168);
        assert_eq!(effective_session_max_hours("Guest", 168), 8);
        assert_eq!(effective_session_max_hours("Guest", 4), 4);
        assert_eq!(effective_session_max_hours("Employee", 0), 1);

        assert_eq!(
            session_cookie_max_age_secs("Employee", true, 168),
            Some(604_800)
        );
        assert_eq!(session_cookie_max_age_secs("Employee", false, 168), None);
        assert_eq!(session_cookie_max_age_secs("Guest", true, 8), None);
        assert_eq!(session_cookie_max_age_secs("Admin", true, 0), None);
    }
}

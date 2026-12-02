use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use hmac::{Hmac, Mac};
use qrcode::render::svg;
use qrcode::{Color, EcLevel, QrCode};
use rand::rngs::OsRng;
use rand::RngCore;
use sha1::Sha1;

use crate::security::constant_time_eq;
use crate::AppError;

type HmacSha1 = Hmac<Sha1>;

pub const TOTP_PERIOD: i64 = 30;
pub const TOTP_DIGITS: u32 = 6;
const SECRET_BYTES: usize = 20;
const BASE32_ALPHABET: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";

pub fn generate_secret() -> String {
    let mut bytes = [0u8; SECRET_BYTES];
    OsRng.fill_bytes(&mut bytes);
    base32_encode(&bytes)
}

pub fn base32_encode(data: &[u8]) -> String {
    if data.is_empty() {
        return String::new();
    }
    let mut out = String::with_capacity((data.len() * 8).div_ceil(5));
    let mut buffer: u32 = 0;
    let mut bits_left: u8 = 0;
    for &b in data {
        buffer = (buffer << 8) | u32::from(b);
        bits_left += 8;
        while bits_left >= 5 {
            bits_left -= 5;
            let idx = ((buffer >> bits_left) & 0x1f) as usize;
            out.push(BASE32_ALPHABET[idx] as char);
        }
    }
    if bits_left > 0 {
        let idx = ((buffer << (5 - bits_left)) & 0x1f) as usize;
        out.push(BASE32_ALPHABET[idx] as char);
    }
    out
}

pub fn base32_decode(secret: &str) -> Option<Vec<u8>> {
    if secret.is_empty() {
        return None;
    }
    let mut out = Vec::with_capacity(secret.len() * 5 / 8);
    let mut buffer: u32 = 0;
    let mut bits_left: u8 = 0;
    for b in secret.bytes() {
        let val = match b {
            b'A'..=b'Z' => b - b'A',
            b'2'..=b'7' => b - b'2' + 26,
            _ => return None,
        };
        buffer = (buffer << 5) | u32::from(val);
        bits_left += 5;
        if bits_left >= 8 {
            bits_left -= 8;
            out.push(((buffer >> bits_left) & 0xff) as u8);
        }
    }
    if out.is_empty() {
        None
    } else {
        Some(out)
    }
}

pub fn is_valid_secret(secret: &str) -> bool {
    (16..=64).contains(&secret.len()) && secret.bytes().all(|b| matches!(b, b'A'..=b'Z' | b'2'..=b'7'))
}

pub fn is_valid_code(code: &str) -> bool {
    code.len() == 6 && code.bytes().all(|b| b.is_ascii_digit())
}

fn hotp(key: &[u8], counter: i64) -> String {
    let mut mac = HmacSha1::new_from_slice(key).expect("HMAC accepts keys of any size");
    mac.update(&counter.to_be_bytes());
    let digest = mac.finalize().into_bytes();
    let offset = (digest[19] & 0x0f) as usize;
    let bin_code = (u32::from(digest[offset] & 0x7f) << 24)
        | (u32::from(digest[offset + 1]) << 16)
        | (u32::from(digest[offset + 2]) << 8)
        | u32::from(digest[offset + 3]);
    let otp = bin_code % 10u32.pow(TOTP_DIGITS);
    format!("{otp:06}")
}

pub fn totp_code(secret: &str, unix_time: i64) -> Option<String> {
    if !is_valid_secret(secret) {
        return None;
    }
    let key = base32_decode(secret)?;
    let counter = unix_time.div_euclid(TOTP_PERIOD);
    Some(hotp(&key, counter))
}

/// Mirrors `Totp::verifyStep()` in `src/Totp.php`:
/// Checks all candidate steps in `[counter - window, counter + window]` without early return
/// and returns the highest matching step number.
pub fn verify_step(secret: &str, code: &str, window: i64, unix_time: i64) -> Option<i64> {
    if !is_valid_code(code) || !is_valid_secret(secret) {
        return None;
    }
    let w = if (0..=10).contains(&window) { window } else { 0 };
    let key = base32_decode(secret)?;
    let counter = unix_time.div_euclid(TOTP_PERIOD);

    let mut matched: Option<i64> = None;
    for delta in -w..=w {
        let step = counter + delta;
        let expected = hotp(&key, step);
        if constant_time_eq(&expected, code) {
            matched = Some(match matched {
                Some(prev) => prev.max(step),
                None => step,
            });
        }
    }
    matched
}

pub fn otpauth_uri(username: &str, secret: &str) -> String {
    let encoded_issuer = "%EB%AA%A8%EC%95%84"; // "모아"
    let encoded_user = percent_encode_ascii(username);
    format!(
        "otpauth://totp/{encoded_issuer}:{encoded_user}?secret={secret}&issuer={encoded_issuer}&algorithm=SHA1&digits=6&period=30"
    )
}

/// Boolean matrix representation of a QR code for client `<canvas>` rendering (`drawMfaQr`).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct QrMatrix {
    pub size: usize,
    pub rows: Vec<String>,
}

/// Encodes `uri` into a compact `QrMatrix` (`'1'` dark / `'0'` light rows).
pub fn qr_matrix(uri: &str) -> Result<QrMatrix, AppError> {
    let code = QrCode::with_error_correction_level(uri.as_bytes(), EcLevel::M)
        .map_err(|e| AppError::Internal(format!("qr encode failed: {e}")))?;
    let size = code.width();
    let colors = code.to_colors();
    let rows = colors
        .chunks(size)
        .map(|row| {
            row.iter()
                .map(|c| if *c == Color::Dark { '1' } else { '0' })
                .collect()
        })
        .collect();
    Ok(QrMatrix { size, rows })
}

/// Renders an `otpauth://` provisioning URI into an inline-safe SVG data URI for QR scanning.
pub fn qr_svg_data_uri(uri: &str) -> Result<String, AppError> {
    let code = QrCode::with_error_correction_level(uri.as_bytes(), EcLevel::M)
        .map_err(|e| AppError::Internal(format!("qr encode failed: {e}")))?;
    let svg_xml = code
        .render::<svg::Color<'_>>()
        .min_dimensions(220, 220)
        .quiet_zone(true)
        .dark_color(svg::Color("#111111"))
        .light_color(svg::Color("#ffffff"))
        .build();
    let encoded = BASE64.encode(svg_xml.as_bytes());
    Ok(format!("data:image/svg+xml;base64,{encoded}"))
}

fn percent_encode_ascii(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base32_roundtrip() {
        let raw = b"12345678901234567890";
        let enc = base32_encode(raw);
        assert_eq!(enc, "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ");
        assert_eq!(base32_decode(&enc).as_deref(), Some(raw.as_slice()));
    }

    #[test]
    fn rfc6238_sha1_vectors_match() {
        let secret = "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ";
        // RFC 6238 Appendix B: 8-digit 94287082 -> 6-digit 287082 at t=59 (step=1)
        assert_eq!(totp_code(secret, 59).as_deref(), Some("287082"));
        assert_eq!(verify_step(secret, "287082", 0, 59), Some(1));
        assert_eq!(verify_step(secret, "000000", 0, 59), None);
        // t=1111111109 (step=37037036): 8-digit 07081804 -> 6-digit 081804
        assert_eq!(totp_code(secret, 1_111_111_109).as_deref(), Some("081804"));
        assert_eq!(verify_step(secret, "081804", 0, 1_111_111_109), Some(37_037_036));
    }

    #[test]
    fn generated_secret_has_valid_shape() {
        let sec = generate_secret();
        assert_eq!(sec.len(), 32);
        assert!(is_valid_secret(&sec));
        let uri = otpauth_uri("admin01", &sec);
        assert!(uri.starts_with("otpauth://totp/"));
        assert!(uri.contains(&sec));
    }

    #[test]
    fn qr_svg_data_uri_produces_valid_svg_data_url() {
        let sec = "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ";
        let uri = otpauth_uri("admin01", sec);
        let data_uri = qr_svg_data_uri(&uri).expect("qr generation should succeed");
        let b64 = data_uri
            .strip_prefix("data:image/svg+xml;base64,")
            .expect("must return SVG base64 data URI");
        let decoded = BASE64.decode(b64).expect("must be valid base64");
        let svg_str = String::from_utf8(decoded).expect("must be UTF-8 SVG");
        assert!(svg_str.contains("<svg"));
        assert!(svg_str.contains("</svg>"));
        assert!(svg_str.contains("#111111"));
        assert!(svg_str.contains("#ffffff"));
    }

    #[test]
    fn qr_matrix_matches_canvas_contract() {
        let sec = "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ";
        let uri = otpauth_uri("admin01", sec);
        let qr = qr_matrix(&uri).expect("qr_matrix should succeed");
        assert!(qr.size >= 21);
        assert_eq!(qr.rows.len(), qr.size);
        for row in &qr.rows {
            assert_eq!(row.len(), qr.size);
            assert!(row.bytes().all(|b| b == b'0' || b == b'1'));
        }
        assert!(qr.rows.iter().any(|r| r.contains('1')));
    }
}

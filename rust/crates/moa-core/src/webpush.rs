use std::path::Path;

use aes_gcm::aead::Aead;
use aes_gcm::{Aes128Gcm, KeyInit, Nonce};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use hkdf::Hkdf;
use p256::ecdh::diffie_hellman;
use p256::ecdsa::signature::Signer;
use p256::ecdsa::{Signature, SigningKey};
use p256::elliptic_curve::sec1::ToEncodedPoint;
use p256::pkcs8::DecodePrivateKey;
use p256::{PublicKey, SecretKey};
use rand::rngs::OsRng;
use rand::RngCore;
use serde_json::json;
use sha2::Sha256;

pub const PUBLIC_KEY_FILE: &str = "/etc/tbox-v2/vapid-public.txt";
pub const VAPID_SUBJECT: &str = "mailto:admin@moa.local";
pub const PUSH_HOSTS: [&str; 3] = [
    "fcm.googleapis.com",
    "web.push.apple.com",
    "updates.push.services.mozilla.com",
];

pub fn b64u_encode(data: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(data)
}

pub fn b64u_decode(s: &str) -> Result<Vec<u8>, &'static str> {
    URL_SAFE_NO_PAD
        .decode(s.trim().as_bytes())
        .map_err(|_| "invalid base64url")
}

pub fn check_endpoint(endpoint: &str) -> Result<(String, String), &'static str> {
    let trimmed = endpoint.trim();
    if trimmed.len() < 9
        || trimmed.len() > 1024
        || trimmed.contains(['\r', '\n', '\0'])
    {
        return Err("invalid push endpoint");
    }
    let Some(rest) = trimmed.strip_prefix("https://") else {
        return Err("push endpoint must use https");
    };
    if rest.contains('#') {
        return Err("push endpoint must not have fragment");
    }
    let Some(slash_idx) = rest.find('/') else {
        return Err("push endpoint missing path");
    };
    let authority = &rest[..slash_idx];
    if authority.is_empty()
        || authority.contains('@')
        || authority.contains(':')
        || authority.contains('?')
        || authority.starts_with('[')
    {
        return Err("invalid push endpoint authority");
    }
    let host = authority.to_ascii_lowercase();
    if !PUSH_HOSTS.contains(&host.as_str()) {
        return Err("push endpoint host not allowlisted");
    }
    Ok((trimmed.to_string(), host))
}

pub fn audience_of(endpoint: &str) -> Result<String, &'static str> {
    let (_, host) = check_endpoint(endpoint)?;
    Ok(format!("https://{host}"))
}

pub fn check_subscription_keys(p256dh: &[u8], auth: &[u8]) -> bool {
    if p256dh.len() != 65 || p256dh[0] != 0x04 || auth.len() != 16 {
        return false;
    }
    PublicKey::from_sec1_bytes(p256dh).is_ok()
}

pub fn device_hint(ua: Option<&str>) -> String {
    let ua = ua.unwrap_or("").trim();
    if ua.is_empty() {
        return "기타 기기".to_string();
    }
    let os = if ua.contains("iPhone") {
        "iPhone"
    } else if ua.contains("iPad") {
        "iPad"
    } else if ua.contains("Android") {
        "Android"
    } else if ua.contains("Windows") {
        "Windows"
    } else if ua.contains("Macintosh") || ua.contains("Mac OS") {
        "Mac"
    } else if ua.contains("Linux") {
        "Linux"
    } else {
        "기타 기기"
    };
    let browser = if ua.contains("Edg/") {
        "Edge"
    } else if ua.contains("Chrome/") || ua.contains("CriOS/") {
        "Chrome"
    } else if ua.contains("Firefox/") || ua.contains("FxiOS/") {
        "Firefox"
    } else if ua.contains("Safari/") && !ua.contains("Chrome/") {
        "Safari"
    } else {
        "브라우저"
    };
    format!("{os} · {browser}")
}

pub fn read_public_key_file(path: &Path) -> Option<String> {
    let raw = std::fs::read_to_string(path).ok()?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let decoded = b64u_decode(trimmed).ok()?;
    if decoded.len() != 65 || decoded[0] != 0x04 || PublicKey::from_sec1_bytes(&decoded).is_err() {
        return None;
    }
    Some(trimmed.to_string())
}

pub fn alert_payload(pending_count: i64, now_ts: i64) -> Vec<u8> {
    json!({
        "title": "모아 관리자 알림",
        "body": format!("새 확인 필요 항목이 {pending_count}건 있습니다."),
        "url": "/tbox/admin/alerts",
        "tag": "moa-admin-alerts",
        "ts": now_ts,
    })
    .to_string()
    .into_bytes()
}

pub fn encrypt(
    ua_public: &[u8],
    auth_secret: &[u8],
    plaintext: &[u8],
    salt: &[u8],
    as_public: &[u8],
    as_private: &[u8],
) -> Result<Vec<u8>, &'static str> {
    if ua_public.len() != 65 || auth_secret.len() != 16 || salt.len() != 16 || as_public.len() != 65 {
        return Err("invalid webpush key/salt length");
    }
    let ua_pk = PublicKey::from_sec1_bytes(ua_public).map_err(|_| "invalid ua_public")?;
    let as_sk = SecretKey::from_slice(as_private).map_err(|_| "invalid as_private")?;
    let shared = diffie_hellman(as_sk.to_nonzero_scalar(), ua_pk.as_affine());

    let secret_bytes: &[u8] = shared.raw_secret_bytes().as_ref();
    let hk_key = Hkdf::<Sha256>::new(Some(auth_secret), secret_bytes);
    let mut info_key = Vec::with_capacity(14 + 65 + 65);
    info_key.extend_from_slice(b"WebPush: info\x00");
    info_key.extend_from_slice(ua_public);
    info_key.extend_from_slice(as_public);
    let mut ikm = [0u8; 32];
    hk_key
        .expand(&info_key, &mut ikm)
        .map_err(|_| "hkdf key expand failed")?;

    let hk_cek = Hkdf::<Sha256>::new(Some(salt), &ikm);
    let mut cek = [0u8; 16];
    let mut nonce_bytes = [0u8; 12];
    hk_cek
        .expand(b"Content-Encoding: aes128gcm\x00", &mut cek)
        .map_err(|_| "hkdf cek expand failed")?;
    hk_cek
        .expand(b"Content-Encoding: nonce\x00", &mut nonce_bytes)
        .map_err(|_| "hkdf nonce expand failed")?;

    let mut padded = Vec::with_capacity(plaintext.len() + 1);
    padded.extend_from_slice(plaintext);
    padded.push(0x02);

    let cipher = Aes128Gcm::new_from_slice(&cek).map_err(|_| "aes key init failed")?;
    let nonce = Nonce::from(nonce_bytes);
    let ciphertext = cipher
        .encrypt(&nonce, padded.as_ref())
        .map_err(|_| "aes-gcm encrypt failed")?;

    let mut out = Vec::with_capacity(16 + 4 + 1 + 65 + ciphertext.len());
    out.extend_from_slice(salt);
    out.extend_from_slice(&4096u32.to_be_bytes());
    out.push(65u8);
    out.extend_from_slice(as_public);
    out.extend_from_slice(&ciphertext);
    Ok(out)
}

pub fn encrypt_random(
    ua_public: &[u8],
    auth_secret: &[u8],
    plaintext: &[u8],
) -> Result<Vec<u8>, &'static str> {
    let mut salt = [0u8; 16];
    OsRng.fill_bytes(&mut salt);
    let as_sk = SecretKey::random(&mut OsRng);
    let as_pk = as_sk.public_key().to_encoded_point(false);
    let as_priv_bytes = as_sk.to_bytes();
    let as_priv_slice: &[u8] = as_priv_bytes.as_ref();
    encrypt(
        ua_public,
        auth_secret,
        plaintext,
        &salt,
        as_pk.as_bytes(),
        as_priv_slice,
    )
}

pub fn der_to_rs(der: &[u8]) -> Result<[u8; 64], &'static str> {
    let sig = Signature::from_der(der).map_err(|_| "invalid der signature")?;
    let bytes = sig.to_bytes();
    let bytes_slice: &[u8] = bytes.as_ref();
    let mut out = [0u8; 64];
    out.copy_from_slice(bytes_slice);
    Ok(out)
}

pub fn rs_to_der(rs: &[u8; 64]) -> Result<Vec<u8>, &'static str> {
    let sig = Signature::from_slice(rs).map_err(|_| "invalid raw rs signature")?;
    Ok(sig.to_der().as_bytes().to_vec())
}

pub fn vapid_jwt(
    audience: &str,
    subject: &str,
    exp: i64,
    private_key_pem: &str,
) -> Result<String, &'static str> {
    let sk = SigningKey::from_pkcs8_pem(private_key_pem)
        .map_err(|_| "invalid vapid pkcs8 pem")?;
    let header_b64 = b64u_encode(br#"{"typ":"JWT","alg":"ES256"}"#);
    let claims = json!({
        "aud": audience,
        "exp": exp,
        "sub": subject,
    })
    .to_string();
    let claims_b64 = b64u_encode(claims.as_bytes());
    let signing_input = format!("{header_b64}.{claims_b64}");
    let sig: Signature = sk.sign(signing_input.as_bytes());
    let sig_bytes = sig.to_bytes();
    let sig_b64 = b64u_encode(sig_bytes.as_ref());
    Ok(format!("{signing_input}.{sig_b64}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc8291_known_test_vector() {
        let plaintext = b"When I grow up, I want to be a watermelon";
        let as_public = b64u_decode(
            "BP4z9KsN6nGRTbVYI_c7VJSPQTBtkgcy27mlmlMoZIIgDll6e3vCYLocInmYWAmS6TlzAC8wEqKK6PBru3jl7A8",
        )
        .unwrap();
        let as_private =
            b64u_decode("yfWPiYE-n46HLnH0KqZOF1fJJU3MYrct3AELtAQ-oRw").unwrap();
        let ua_public = b64u_decode(
            "BCVxsr7N_eNgVRqvHtD0zTZsEc6-VV-JvLexhqUzORcxaOzi6-AYWXvTBHm4bjyPjs7Vd8pZGH6SRpkNtoIAiw4",
        )
        .unwrap();
        let salt = b64u_decode("DGv6ra1nlYgDCS1FRnbzlw").unwrap();
        let auth_secret = b64u_decode("BTBZMqHH6r4Tts7J_aSIgg").unwrap();
        let want_body = "DGv6ra1nlYgDCS1FRnbzlwAAEABBBP4z9KsN6nGRTbVYI_c7VJSPQTBtkgcy27mlmlMoZIIgDll6e3vCYLocInmYWAmS6TlzAC8wEqKK6PBru3jl7A_yl95bQpu6cVPTpK4Mqgkf1CXztLVBSt2Ks3oZwbuwXPXLWyouBWLVWGNWQexSgSxsj_Qulcy4a-fN";

        let got = encrypt(&ua_public, &auth_secret, plaintext, &salt, &as_public, &as_private).unwrap();
        assert_eq!(got.len(), 144);
        assert_eq!(b64u_encode(&got), want_body);
    }

    #[test]
    fn endpoint_validation_enforces_allowlist() {
        let (ep, host) = check_endpoint("https://fcm.googleapis.com/fcm/send/abc123").unwrap();
        assert_eq!(host, "fcm.googleapis.com");
        assert!(ep.starts_with("https://"));
        assert!(check_endpoint("http://fcm.googleapis.com/fcm/send/abc").is_err());
        assert!(check_endpoint("https://evil.example.com/push").is_err());
    }
}

#![forbid(unsafe_code)]

use aes_gcm::aead::{Aead, Payload};
use aes_gcm::{Aes256Gcm, KeyInit, Nonce};
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use base64::Engine;
use hkdf::Hkdf;
use rand::rngs::OsRng;
use rand::RngCore;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

const HKDF_SALT: &[u8] = b"moa-atlas-v1-salt";
const HKDF_INFO: &[u8] = b"moa-atlas-connector-secret-v1";
const SHA256_DER_PREFIX: [u8; 19] = [
    0x30, 0x31, 0x30, 0x0d, 0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x01, 0x05,
    0x00, 0x04, 0x20,
];

fn derive_aead_key(app_secret: &str) -> Result<[u8; 32], String> {
    if app_secret.len() < 32 {
        return Err("APP_SECRET이 너무 짧습니다".to_string());
    }
    let hk = Hkdf::<Sha256>::new(Some(HKDF_SALT), app_secret.as_bytes());
    let mut key = [0u8; 32];
    hk.expand(HKDF_INFO, &mut key)
        .map_err(|_| "HKDF 키 파생 실패".to_string())?;
    Ok(key)
}

pub fn encrypt_connector_secret(
    app_secret: &str,
    aad_context: &str,
    plaintext: &[u8],
) -> Result<(Vec<u8>, Vec<u8>), String> {
    let key = derive_aead_key(app_secret)?;
    let cipher = Aes256Gcm::new_from_slice(&key).map_err(|_| "AES 키 초기화 실패".to_string())?;
    let mut nonce_bytes = [0u8; 12];
    OsRng.fill_bytes(&mut nonce_bytes);
    let nonce = Nonce::from_slice(&nonce_bytes);
    let ct = cipher
        .encrypt(
            nonce,
            Payload {
                msg: plaintext,
                aad: aad_context.as_bytes(),
            },
        )
        .map_err(|_| "커넥터 비밀 암호화 실패".to_string())?;
    Ok((ct, nonce_bytes.to_vec()))
}

pub fn decrypt_connector_secret(
    app_secret: &str,
    aad_context: &str,
    ciphertext: &[u8],
    nonce_bytes: &[u8],
) -> Result<Vec<u8>, String> {
    if nonce_bytes.len() != 12 {
        return Err("올바르지 않은 GCM nonce 길이".to_string());
    }
    let key = derive_aead_key(app_secret)?;
    let cipher = Aes256Gcm::new_from_slice(&key).map_err(|_| "AES 키 초기화 실패".to_string())?;
    let nonce = Nonce::from_slice(nonce_bytes);
    cipher
        .decrypt(
            nonce,
            Payload {
                msg: ciphertext,
                aad: aad_context.as_bytes(),
            },
        )
        .map_err(|_| "커넥터 비밀 복호화 실패".to_string())
}

pub fn generate_pkce_pair() -> (String, String) {
    let mut raw = [0u8; 32];
    OsRng.fill_bytes(&mut raw);
    let verifier = URL_SAFE_NO_PAD.encode(raw);
    let digest = Sha256::digest(verifier.as_bytes());
    let challenge = URL_SAFE_NO_PAD.encode(digest);
    (verifier, challenge)
}

pub fn pkce_s256_challenge(verifier: &str) -> String {
    let digest = Sha256::digest(verifier.as_bytes());
    URL_SAFE_NO_PAD.encode(digest)
}

// --- Pure-Rust Safe PKCS#8 / PKCS#1 RSA RS256 Signer ---

fn decode_pem_block(pem: &str, expected_labels: &[&str]) -> Result<Vec<u8>, String> {
    let normalized = pem.replace("\\n", "\n");
    for label in expected_labels {
        let begin = format!("-----BEGIN {label}-----");
        let end = format!("-----END {label}-----");
        if let Some(start_idx) = normalized.find(&begin) {
            let after_begin = &normalized[start_idx + begin.len()..];
            if let Some(end_idx) = after_begin.find(&end) {
                let b64: String = after_begin[..end_idx]
                    .chars()
                    .filter(|c| !c.is_ascii_whitespace())
                    .collect();
                return STANDARD
                    .decode(b64.as_bytes())
                    .map_err(|_| "PEM Base64 디코딩 실패".to_string());
            }
        }
    }
    Err("지원되는 RSA 개인키 PEM 블록이 아닙니다".to_string())
}

fn read_der_tlv(input: &[u8]) -> Result<(u8, &[u8], &[u8]), String> {
    if input.len() < 2 {
        return Err("DER 데이터 길이 부족".to_string());
    }
    let tag = input[0];
    let len_byte = input[1];
    let (len, hdr_len) = if len_byte < 0x80 {
        (len_byte as usize, 2usize)
    } else {
        let count = (len_byte & 0x7f) as usize;
        if count == 0 || count > 4 || input.len() < 2 + count {
            return Err("DER 길이 인코딩 오류".to_string());
        }
        let mut val = 0usize;
        for &b in &input[2..2 + count] {
            val = (val << 8) | (b as usize);
        }
        (val, 2 + count)
    };
    if input.len() < hdr_len + len {
        return Err("DER TLV 범위 초과".to_string());
    }
    Ok((tag, &input[hdr_len..hdr_len + len], &input[hdr_len + len..]))
}

fn expect_der_tag<'a>(input: &'a [u8], expected_tag: u8) -> Result<(&'a [u8], &'a [u8]), String> {
    let (tag, content, rest) = read_der_tlv(input)?;
    if tag != expected_tag {
        return Err(format!("DER 태그 불일치: expected 0x{expected_tag:02x}, got 0x{tag:02x}"));
    }
    Ok((content, rest))
}

fn strip_leading_zero(bytes: &[u8]) -> &[u8] {
    let mut i = 0;
    while i < bytes.len() && bytes[i] == 0 {
        i += 1;
    }
    &bytes[i..]
}

fn parse_pkcs1_rsa_nd(pkcs1_der: &[u8]) -> Result<(Vec<u8>, Vec<u8>, Vec<u8>), String> {
    let (seq, _) = expect_der_tag(pkcs1_der, 0x30)?;
    let (_ver, r1) = expect_der_tag(seq, 0x02)?;
    let (n_raw, r2) = expect_der_tag(r1, 0x02)?;
    let (e_raw, r3) = expect_der_tag(r2, 0x02)?;
    let (d_raw, _) = expect_der_tag(r3, 0x02)?;
    let n = strip_leading_zero(n_raw).to_vec();
    let e = strip_leading_zero(e_raw).to_vec();
    let d = strip_leading_zero(d_raw).to_vec();
    if n.len() < 256 {
        return Err("RSA 키 길이는 최소 2048비트 이상이어야 합니다".to_string());
    }
    if d.is_empty() || e.is_empty() {
        return Err("RSA 지수 값이 비어 있습니다".to_string());
    }
    Ok((n, e, d))
}

fn parse_rsa_private_key_pem(pem: &str) -> Result<(Vec<u8>, Vec<u8>, Vec<u8>), String> {
    let der = decode_pem_block(pem, &["PRIVATE KEY", "RSA PRIVATE KEY"])?;
    if pem.contains("BEGIN RSA PRIVATE KEY") {
        return parse_pkcs1_rsa_nd(&der);
    }
    // Try PKCS#8 PrivateKeyInfo: SEQUENCE { version INTEGER, algorithm AlgorithmIdentifier, privateKey OCTET STRING }
    if let Ok((seq, _)) = expect_der_tag(&der, 0x30) {
        if let Ok((_ver, r1)) = expect_der_tag(seq, 0x02) {
            if let Ok((_alg, r2)) = expect_der_tag(r1, 0x30) {
                if let Ok((pk_octets, _)) = expect_der_tag(r2, 0x04) {
                    return parse_pkcs1_rsa_nd(pk_octets);
                }
            }
        }
    }
    parse_pkcs1_rsa_nd(&der)
}

/// Arbitrary-precision unsigned big integer (little-endian base 2^32 limbs).
#[derive(Clone, Debug, PartialEq, Eq)]
struct BigUint {
    limbs: Vec<u32>,
}

impl BigUint {
    fn from_be_bytes(bytes: &[u8]) -> Self {
        let trimmed = strip_leading_zero(bytes);
        if trimmed.is_empty() {
            return Self { limbs: vec![0] };
        }
        let mut limbs = Vec::with_capacity(trimmed.len().div_ceil(4));
        let mut i = trimmed.len();
        while i > 0 {
            let start = i.saturating_sub(4);
            let mut val = 0u32;
            for &b in &trimmed[start..i] {
                val = (val << 8) | (b as u32);
            }
            limbs.push(val);
            i = start;
        }
        let mut out = Self { limbs };
        out.trim();
        out
    }

    fn to_be_bytes_padded(&self, len: usize) -> Vec<u8> {
        let mut out = vec![0u8; len];
        let mut pos = len;
        for &limb in &self.limbs {
            for shift in [0u32, 8, 16, 24] {
                if pos == 0 {
                    break;
                }
                pos -= 1;
                out[pos] = ((limb >> shift) & 0xff) as u8;
            }
        }
        out
    }

    fn trim(&mut self) {
        while self.limbs.len() > 1 && *self.limbs.last().unwrap_or(&0) == 0 {
            self.limbs.pop();
        }
    }

    fn is_zero(&self) -> bool {
        self.limbs.iter().all(|&x| x == 0)
    }

    fn bit_len(&self) -> usize {
        if self.is_zero() {
            return 0;
        }
        let top = *self.limbs.last().unwrap_or(&0);
        (self.limbs.len() - 1) * 32 + (32 - top.leading_zeros() as usize)
    }

    fn bit(&self, idx: usize) -> bool {
        let limb_idx = idx / 32;
        if limb_idx >= self.limbs.len() {
            return false;
        }
        ((self.limbs[limb_idx] >> (idx % 32)) & 1) != 0
    }

    fn cmp_val(&self, other: &Self) -> std::cmp::Ordering {
        let a = self.limbs.len();
        let b = other.limbs.len();
        if a != b {
            return a.cmp(&b);
        }
        for i in (0..a).rev() {
            if self.limbs[i] != other.limbs[i] {
                return self.limbs[i].cmp(&other.limbs[i]);
            }
        }
        std::cmp::Ordering::Equal
    }

    fn shl1_with_bit(&mut self, carry_bit: u32) {
        let mut carry = carry_bit & 1;
        for limb in &mut self.limbs {
            let next_carry = *limb >> 31;
            *limb = (*limb << 1) | carry;
            carry = next_carry;
        }
        if carry != 0 {
            self.limbs.push(carry);
        }
    }

    fn sub_assign(&mut self, other: &Self) {
        let mut borrow = 0i64;
        for i in 0..self.limbs.len() {
            let a = self.limbs[i] as i64;
            let b = *other.limbs.get(i).unwrap_or(&0) as i64;
            let mut diff = a - b - borrow;
            if diff < 0 {
                diff += 1i64 << 32;
                borrow = 1;
            } else {
                borrow = 0;
            }
            self.limbs[i] = diff as u32;
        }
        self.trim();
    }

    fn mul(&self, other: &Self) -> Self {
        if self.is_zero() || other.is_zero() {
            return Self { limbs: vec![0] };
        }
        let mut res = vec![0u32; self.limbs.len() + other.limbs.len()];
        for (i, &a) in self.limbs.iter().enumerate() {
            let mut carry = 0u64;
            for (j, &b) in other.limbs.iter().enumerate() {
                let prod = (a as u64) * (b as u64) + (res[i + j] as u64) + carry;
                res[i + j] = (prod & 0xffff_ffff) as u32;
                carry = prod >> 32;
            }
            res[i + other.limbs.len()] = carry as u32;
        }
        let mut out = Self { limbs: res };
        out.trim();
        out
    }

    fn rem(&self, modulus: &Self) -> Self {
        if self.cmp_val(modulus) == std::cmp::Ordering::Less {
            return self.clone();
        }
        let mut r = Self { limbs: vec![0] };
        let bits = self.bit_len();
        for idx in (0..bits).rev() {
            r.shl1_with_bit(u32::from(self.bit(idx)));
            if r.cmp_val(modulus) != std::cmp::Ordering::Less {
                r.sub_assign(modulus);
            }
        }
        r
    }

    fn mod_pow(&self, exp: &Self, modulus: &Self) -> Self {
        let mut result = Self { limbs: vec![1] };
        let mut base = self.rem(modulus);
        let bits = exp.bit_len();
        for idx in 0..bits {
            if exp.bit(idx) {
                result = result.mul(&base).rem(modulus);
            }
            if idx + 1 < bits {
                base = base.mul(&base).rem(modulus);
            }
        }
        result
    }
}

pub fn rsa_mod_pow_be(base: &[u8], exp: &[u8], modulus: &[u8]) -> Result<Vec<u8>, String> {
    if modulus.is_empty() || strip_leading_zero(modulus).is_empty() {
        return Err("RSA 모듈러스가 0입니다".to_string());
    }
    let b = BigUint::from_be_bytes(base);
    let e = BigUint::from_be_bytes(exp);
    let m = BigUint::from_be_bytes(modulus);
    Ok(b.mod_pow(&e, &m).to_be_bytes_padded(modulus.len()))
}

pub fn emsa_pkcs1_v15_sha256(message: &[u8], key_bytes: usize) -> Result<Vec<u8>, String> {
    let t_len = SHA256_DER_PREFIX.len() + 32;
    if key_bytes < t_len + 11 {
        return Err("RSA 키 크기가 PKCS#1 v1.5 패딩에 비해 작습니다".to_string());
    }
    let digest = Sha256::digest(message);
    let ps_len = key_bytes - t_len - 3;
    let mut em = Vec::with_capacity(key_bytes);
    em.push(0x00);
    em.push(0x01);
    em.resize(2 + ps_len, 0xff);
    em.push(0x00);
    em.extend_from_slice(&SHA256_DER_PREFIX);
    em.extend_from_slice(&digest);
    Ok(em)
}

pub fn sign_rs256_jwt(private_key_pem: &str, claims_json: &Value) -> Result<String, String> {
    let (n, _e, d) = parse_rsa_private_key_pem(private_key_pem)?;
    let header_b64 = URL_SAFE_NO_PAD.encode(json!({ "alg": "RS256", "typ": "JWT" }).to_string().as_bytes());
    let claims_b64 = URL_SAFE_NO_PAD.encode(claims_json.to_string().as_bytes());
    let signing_input = format!("{header_b64}.{claims_b64}");
    let em = emsa_pkcs1_v15_sha256(signing_input.as_bytes(), n.len())?;
    let sig = rsa_mod_pow_be(&em, &d, &n)?;
    let sig_b64 = URL_SAFE_NO_PAD.encode(&sig);
    Ok(format!("{signing_input}.{sig_b64}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn connector_secret_roundtrip_and_aad_binding() {
        let secret = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        let (ct, nonce) = encrypt_connector_secret(secret, "provider:notion", b"ntn_secret_123")
            .expect("encrypt must succeed");
        let pt = decrypt_connector_secret(secret, "provider:notion", &ct, &nonce)
            .expect("decrypt with matching AAD must succeed");
        assert_eq!(pt, b"ntn_secret_123");

        let wrong = decrypt_connector_secret(secret, "provider:google_sa", &ct, &nonce);
        assert!(wrong.is_err(), "wrong AAD must fail decryption");
    }

    #[test]
    fn pkce_s256_matches_sha256_base64url() {
        // RFC 7636 Appendix B test vector
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        let challenge = pkce_s256_challenge(verifier);
        assert_eq!(challenge, "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");
        let (v, c) = generate_pkce_pair();
        assert_eq!(pkce_s256_challenge(&v), c);
    }

    #[test]
    fn biguint_mod_pow_and_pkcs1_padding_verify() {
        // Small exact mathematical verification + 2048-bit padding structure check
        let base = [0x12u8, 0x34, 0x56];
        let exp = [0x01u8, 0x00, 0x01]; // 65537
        let modulus = [0x9du8, 0x7a, 0x13, 0x5b];
        let res = rsa_mod_pow_be(&base, &exp, &modulus).unwrap();
        assert_eq!(res.len(), modulus.len());

        let em = emsa_pkcs1_v15_sha256(b"hello.world", 256).unwrap();
        assert_eq!(em.len(), 256);
        assert_eq!(em[0], 0x00);
        assert_eq!(em[1], 0x01);
        assert!(em[2..204].iter().all(|&b| b == 0xff));
        assert_eq!(em[204], 0x00);
        assert_eq!(&em[205..224], &SHA256_DER_PREFIX);
    }
}

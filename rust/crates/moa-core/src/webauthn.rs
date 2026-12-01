use std::collections::BTreeSet;

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use hmac::{Hmac, Mac};
use p256::ecdsa::signature::Verifier;
use p256::ecdsa::{Signature, VerifyingKey};
use p256::pkcs8::{DecodePublicKey, EncodePublicKey};
use p256::PublicKey;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::security::constant_time_eq;

pub const MAX_PER_USER: usize = 5;
pub const IDLE_DAYS: i64 = 90;
pub const LOGIN_TTL: i64 = 300;
pub const CEREMONY_TTL: i64 = 120;
pub const LOGIN_TIMEOUT_MS: u64 = 300_000;
pub const CEREMONY_TIMEOUT_MS: u64 = 120_000;
pub const MAX_LIVE_LOGIN: i64 = 5000;
pub const PRE_COOKIE: &str = "__Host-tbox_pk";
pub const PRE_COOKIE_HTTP: &str = "tbox_pk";
pub const PRE_COOKIE_MAX_AGE: i64 = 600;
pub const ALG_ES256: i64 = -7;
pub const MAX_CLIENT_DATA: usize = 2048;
pub const MAX_CBOR: usize = 4096;
pub const MAX_SIGNATURE: usize = 72;
pub const MIN_CREDENTIAL_ID: usize = 16;
pub const MAX_CREDENTIAL_ID: usize = 1023;
pub const TRANSPORTS: [&str; 6] = ["internal", "hybrid", "usb", "nfc", "ble", "smart-card"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebAuthnConfig {
    pub rp_id: String,
    pub rp_name: String,
    pub origin: String,
    pub origins: Vec<String>,
    pub is_https: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CborVal {
    Int(i64),
    Bytes(Vec<u8>),
    Text(String),
    Array(Vec<CborVal>),
    Map(Vec<(CborKey, CborVal)>),
    Bool(bool),
    Null,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum CborKey {
    Int(i64),
    Text(String),
}

impl CborVal {
    pub fn map_get_int(&self, k: i64) -> Option<&CborVal> {
        match self {
            Self::Map(entries) => entries.iter().find_map(|(key, val)| match key {
                CborKey::Int(i) if *i == k => Some(val),
                _ => None,
            }),
            _ => None,
        }
    }

    pub fn map_get_text(&self, k: &str) -> Option<&CborVal> {
        match self {
            Self::Map(entries) => entries.iter().find_map(|(key, val)| match key {
                CborKey::Text(s) if s == k => Some(val),
                _ => None,
            }),
            _ => None,
        }
    }

    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Self::Int(v) => Some(*v),
            _ => None,
        }
    }

    pub fn as_bytes(&self) -> Option<&[u8]> {
        match self {
            Self::Bytes(v) => Some(v.as_slice()),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::Text(v) => Some(v.as_str()),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedAuthData {
    pub rp_id_hash: [u8; 32],
    pub flags: u8,
    pub up: bool,
    pub uv: bool,
    pub be: bool,
    pub bs: bool,
    pub at: bool,
    pub ed: bool,
    pub sign_count: u32,
    pub aaguid: Option<[u8; 16]>,
    pub cred_id: Option<Vec<u8>>,
    pub cose_key: Option<CborVal>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ClientData {
    #[serde(rename = "type")]
    pub kind: String,
    pub challenge: String,
    pub origin: String,
    #[serde(rename = "crossOrigin", default)]
    pub cross_origin: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedAttestation {
    pub cred_id: Vec<u8>,
    pub aaguid: Option<Uuid>,
    pub sign_count: i64,
    pub spki_der: Vec<u8>,
    pub backup_eligible: bool,
    pub backed_up: bool,
    pub uv: bool,
}

pub fn b64u_encode(data: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(data)
}

pub fn b64u_decode(s: &str) -> Result<Vec<u8>, &'static str> {
    URL_SAFE_NO_PAD
        .decode(s.as_bytes())
        .map_err(|_| "invalid base64url")
}

fn is_valid_lowercase_hostname(host: &str) -> bool {
    if host.is_empty() || host.len() > 253 {
        return false;
    }
    if host.parse::<std::net::IpAddr>().is_ok() {
        return false;
    }
    host.split('.').all(|label| {
        !label.is_empty()
            && label.len() <= 63
            && label
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            && !label.starts_with('-')
            && !label.ends_with('-')
    })
}

pub fn config_from(app_url: &str) -> Option<WebAuthnConfig> {
    if app_url.is_empty()
        || app_url.len() > 255
        || app_url.bytes().any(|b| b <= 0x20 || b == 0x7f)
    {
        return None;
    }
    let (scheme, rest) = app_url.split_once("://")?;
    if scheme != "https" && scheme != "http" {
        return None;
    }
    let (authority, tail) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, ""),
    };
    if !(tail.is_empty() || tail == "/") {
        return None;
    }
    if authority.is_empty()
        || authority.contains('@')
        || authority.contains('?')
        || authority.contains('#')
        || authority.starts_with('[')
    {
        return None;
    }
    let (host, port) = if let Some((h, p)) = authority.rsplit_once(':') {
        let port_num: u16 = p.parse().ok()?;
        if port_num == 0 {
            return None;
        }
        (h, Some(port_num))
    } else {
        (authority, None)
    };
    if !is_valid_lowercase_hostname(host) {
        return None;
    }
    if scheme == "https" {
        if port.is_some_and(|p| p != 443) {
            return None;
        }
        let last_label = host.rsplit('.').next()?;
        if !host.contains('.') || last_label.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let origin = format!("https://{host}");
        return Some(WebAuthnConfig {
            rp_id: host.to_string(),
            rp_name: "모아".to_string(),
            origin: origin.clone(),
            origins: vec![origin],
            is_https: true,
        });
    }
    if scheme == "http" && host == "localhost" {
        if let Some(p) = port {
            let origin = format!("http://localhost:{p}");
            return Some(WebAuthnConfig {
                rp_id: "localhost".to_string(),
                rp_name: "모아".to_string(),
                origin: origin.clone(),
                origins: vec![origin],
                is_https: false,
            });
        }
    }
    None
}

pub fn user_handle_hmac(user_id: i64, app_secret: &str) -> [u8; 32] {
    let mut mac = <Hmac<Sha256>>::new_from_slice(app_secret.as_bytes())
        .expect("HMAC accepts any key length");
    mac.update(format!("qaredi-passkey-user-handle:{user_id}").as_bytes());
    let result = mac.finalize().into_bytes();
    let mut out = [0u8; 32];
    out.copy_from_slice(&result);
    out
}

pub fn clean_passkey_name(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.chars().count() > 40
        || trimmed.chars().any(|c| c.is_control())
    {
        return None;
    }
    Some(trimmed.to_string())
}

pub fn sanitize_transports(input: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for item in input {
        let lower = item.trim().to_ascii_lowercase();
        if TRANSPORTS.contains(&lower.as_str()) && !out.contains(&lower) {
            out.push(lower);
        }
    }
    out
}

pub fn cbor_decode(data: &[u8]) -> Result<CborVal, &'static str> {
    if data.is_empty() || data.len() > 4096 {
        return Err("cbor size out of bounds");
    }
    let (val, used) = cbor_decode_one(data, 0, 0)?;
    if used != data.len() {
        return Err("cbor trailing bytes");
    }
    Ok(val)
}

fn cbor_decode_prefix(data: &[u8], start: usize) -> Result<(CborVal, usize), &'static str> {
    if data.len() > 4096 {
        return Err("cbor size out of bounds");
    }
    cbor_decode_one(data, start, 0)
}

fn cbor_decode_one(data: &[u8], pos: usize, depth: usize) -> Result<(CborVal, usize), &'static str> {
    if depth > 4 {
        return Err("cbor depth limit");
    }
    let initial = *data.get(pos).ok_or("cbor unexpected eof")?;
    let major = initial >> 5;
    let ai = initial & 0x1f;
    let mut cur = pos + 1;

    if major == 7 {
        return match ai {
            20 => Ok((CborVal::Bool(false), cur)),
            21 => Ok((CborVal::Bool(true), cur)),
            22 | 23 => Ok((CborVal::Null, cur)),
            _ => Err("cbor unsupported simple/float"),
        };
    }

    if major == 6 || ai == 31 {
        return Err("cbor unsupported tag or indefinite length");
    }

    let arg: u64 = if ai < 24 {
        u64::from(ai)
    } else if ai == 24 {
        let b = *data.get(cur).ok_or("cbor eof")?;
        cur += 1;
        u64::from(b)
    } else if ai == 25 {
        let slice = data.get(cur..cur + 2).ok_or("cbor eof")?;
        cur += 2;
        u64::from(u16::from_be_bytes([slice[0], slice[1]]))
    } else if ai == 26 {
        let slice = data.get(cur..cur + 4).ok_or("cbor eof")?;
        cur += 4;
        u64::from(u32::from_be_bytes([slice[0], slice[1], slice[2], slice[3]]))
    } else if ai == 27 {
        let slice = data.get(cur..cur + 8).ok_or("cbor eof")?;
        cur += 8;
        u64::from_be_bytes([
            slice[0], slice[1], slice[2], slice[3], slice[4], slice[5], slice[6], slice[7],
        ])
    } else {
        return Err("cbor invalid additional info");
    };

    match major {
        0 => {
            let v = i64::try_from(arg).map_err(|_| "cbor int overflow")?;
            Ok((CborVal::Int(v), cur))
        }
        1 => {
            let v = i64::try_from(arg)
                .ok()
                .and_then(|x| (-1i64).checked_sub(x))
                .ok_or("cbor negint overflow")?;
            Ok((CborVal::Int(v), cur))
        }
        2 => {
            let len = usize::try_from(arg).map_err(|_| "cbor length overflow")?;
            let end = cur.checked_add(len).ok_or("cbor eof")?;
            let slice = data.get(cur..end).ok_or("cbor eof")?;
            Ok((CborVal::Bytes(slice.to_vec()), end))
        }
        3 => {
            let len = usize::try_from(arg).map_err(|_| "cbor length overflow")?;
            let end = cur.checked_add(len).ok_or("cbor eof")?;
            let slice = data.get(cur..end).ok_or("cbor eof")?;
            let s = std::str::from_utf8(slice)
                .map_err(|_| "cbor invalid utf8")?
                .to_string();
            Ok((CborVal::Text(s), end))
        }
        4 => {
            let len = usize::try_from(arg).map_err(|_| "cbor array overflow")?;
            if len > 256 {
                return Err("cbor array too large");
            }
            let mut items = Vec::with_capacity(len);
            for _ in 0..len {
                let (item, next) = cbor_decode_one(data, cur, depth + 1)?;
                cur = next;
                items.push(item);
            }
            Ok((CborVal::Array(items), cur))
        }
        5 => {
            let len = usize::try_from(arg).map_err(|_| "cbor map overflow")?;
            if len > 256 {
                return Err("cbor map too large");
            }
            let mut entries = Vec::with_capacity(len);
            let mut seen = BTreeSet::new();
            for _ in 0..len {
                let (k_val, next_k) = cbor_decode_one(data, cur, depth + 1)?;
                let key = match k_val {
                    CborVal::Int(i) => CborKey::Int(i),
                    CborVal::Text(s) => CborKey::Text(s),
                    _ => return Err("cbor unsupported map key"),
                };
                if !seen.insert(key.clone()) {
                    return Err("cbor duplicate map key");
                }
                let (v_val, next_v) = cbor_decode_one(data, next_k, depth + 1)?;
                cur = next_v;
                entries.push((key, v_val));
            }
            Ok((CborVal::Map(entries), cur))
        }
        _ => Err("cbor unsupported major type"),
    }
}

pub fn parse_auth_data(auth_data: &[u8]) -> Result<ParsedAuthData, &'static str> {
    if auth_data.len() < 37 {
        return Err("authData too short");
    }
    let mut rp_id_hash = [0u8; 32];
    rp_id_hash.copy_from_slice(&auth_data[..32]);
    let flags = auth_data[32];
    let up = (flags & 0x01) != 0;
    let uv = (flags & 0x04) != 0;
    let be = (flags & 0x08) != 0;
    let bs = (flags & 0x10) != 0;
    let at = (flags & 0x40) != 0;
    let ed = (flags & 0x80) != 0;
    if bs && !be {
        return Err("bs without be");
    }
    let sign_count = u32::from_be_bytes([auth_data[33], auth_data[34], auth_data[35], auth_data[36]]);

    let mut pos = 37usize;
    let mut aaguid_out = None;
    let mut cred_id_out = None;
    let mut cose_out = None;

    if at {
        if auth_data.len() < pos + 18 {
            return Err("authData missing attested credential header");
        }
        let mut aaguid = [0u8; 16];
        aaguid.copy_from_slice(&auth_data[pos..pos + 16]);
        pos += 16;
        let cred_len = u16::from_be_bytes([auth_data[pos], auth_data[pos + 1]]) as usize;
        pos += 2;
        if !(MIN_CREDENTIAL_ID..=MAX_CREDENTIAL_ID).contains(&cred_len)
            || auth_data.len() < pos + cred_len
        {
            return Err("invalid credential id length");
        }
        let cred_id = auth_data[pos..pos + cred_len].to_vec();
        pos += cred_len;
        let (cose_key, next_pos) = cbor_decode_prefix(auth_data, pos)?;
        pos = next_pos;
        aaguid_out = Some(aaguid);
        cred_id_out = Some(cred_id);
        cose_out = Some(cose_key);
    }

    if ed {
        if pos >= auth_data.len() {
            return Err("missing authData extensions");
        }
        let (ext_val, next_pos) = cbor_decode_prefix(auth_data, pos)?;
        if !matches!(ext_val, CborVal::Map(_)) {
            return Err("authData extensions must be a CBOR map");
        }
        pos = next_pos;
    }

    if pos != auth_data.len() {
        return Err("unexpected authData trailing bytes");
    }

    Ok(ParsedAuthData {
        rp_id_hash,
        flags,
        up,
        uv,
        be,
        bs,
        at,
        ed,
        sign_count,
        aaguid: aaguid_out,
        cred_id: cred_id_out,
        cose_key: cose_out,
    })
}

pub fn cose_to_spki(cose: &CborVal) -> Result<(Vec<u8>, Vec<u8>), &'static str> {
    let kty = cose.map_get_int(1).and_then(CborVal::as_i64);
    let alg = cose.map_get_int(3).and_then(CborVal::as_i64);
    let crv = cose.map_get_int(-1).and_then(CborVal::as_i64);
    let x = cose.map_get_int(-2).and_then(CborVal::as_bytes);
    let y = cose.map_get_int(-3).and_then(CborVal::as_bytes);
    if kty != Some(2) || alg != Some(ALG_ES256) || crv != Some(1) {
        return Err("unsupported cose key parameters");
    }
    let (Some(x), Some(y)) = (x, y) else {
        return Err("missing ec coordinates");
    };
    if x.len() != 32 || y.len() != 32 {
        return Err("invalid ec coordinate size");
    }
    let mut raw = Vec::with_capacity(65);
    raw.push(0x04);
    raw.extend_from_slice(x);
    raw.extend_from_slice(y);
    let pk = PublicKey::from_sec1_bytes(&raw).map_err(|_| "invalid p256 public key")?;
    let spki = pk
        .to_public_key_der()
        .map_err(|_| "failed spki encode")?
        .as_bytes()
        .to_vec();
    Ok((raw, spki))
}

pub fn verify_signature(
    spki_der: &[u8],
    auth_data: &[u8],
    client_data_json: &[u8],
    der_sig: &[u8],
) -> bool {
    if der_sig.is_empty() || der_sig.len() > MAX_SIGNATURE {
        return false;
    }
    let Ok(vk) = VerifyingKey::from_public_key_der(spki_der) else {
        return false;
    };
    let Ok(sig) = Signature::from_der(der_sig) else {
        return false;
    };
    let norm = sig.normalize_s().unwrap_or(sig);
    let client_hash = Sha256::digest(client_data_json);
    let mut msg = Vec::with_capacity(auth_data.len() + 32);
    msg.extend_from_slice(auth_data);
    msg.extend_from_slice(&client_hash);
    vk.verify(&msg, &norm).is_ok()
}

pub fn parse_client_data(
    raw: &[u8],
    expected_type: &str,
    expected_challenge_b64u: &str,
    allowed_origins: &[String],
) -> Result<ClientData, &'static str> {
    if raw.is_empty() || raw.len() > MAX_CLIENT_DATA {
        return Err("clientDataJSON size out of bounds");
    }
    let parsed: ClientData =
        serde_json::from_slice(raw).map_err(|_| "invalid clientDataJSON")?;
    if parsed.kind != expected_type {
        return Err("clientDataJSON type mismatch");
    }
    let challenge_bytes = b64u_decode(&parsed.challenge)?;
    if challenge_bytes.len() != 32 {
        return Err("clientDataJSON challenge length invalid");
    }
    if !constant_time_eq(&parsed.challenge, expected_challenge_b64u) {
        return Err("clientDataJSON challenge mismatch");
    }
    if !allowed_origins.iter().any(|o| o == &parsed.origin) {
        return Err("clientDataJSON origin mismatch");
    }
    if parsed.cross_origin {
        return Err("crossOrigin not allowed");
    }
    Ok(parsed)
}

pub fn verify_rp_id_hash(auth_data: &ParsedAuthData, rp_id: &str) -> bool {
    let expected = Sha256::digest(rp_id.as_bytes());
    let expected_bytes: &[u8] = expected.as_ref();
    let mut diff = 0u8;
    for (a, b) in auth_data.rp_id_hash.iter().zip(expected_bytes.iter()) {
        diff |= a ^ b;
    }
    diff == 0
}

pub fn verify_attestation(att_obj_bytes: &[u8], rp_id: &str) -> Result<VerifiedAttestation, &'static str> {
    let att_obj = cbor_decode(att_obj_bytes)?;
    let CborVal::Map(ref entries) = att_obj else {
        return Err("attestationObject must be a map");
    };
    let mut keys: Vec<&str> = entries
        .iter()
        .filter_map(|(k, _)| match k {
            CborKey::Text(s) => Some(s.as_str()),
            _ => None,
        })
        .collect();
    keys.sort_unstable();
    if entries.len() != 3 || keys != ["attStmt", "authData", "fmt"] {
        return Err("attestationObject invalid keys");
    }
    let fmt = att_obj.map_get_text("fmt").and_then(CborVal::as_str);
    let stmt = att_obj.map_get_text("attStmt");
    let auth_data_raw = att_obj
        .map_get_text("authData")
        .and_then(CborVal::as_bytes);
    let (Some("none"), Some(CborVal::Map(stmt_entries)), Some(auth_data_raw)) =
        (fmt, stmt, auth_data_raw)
    else {
        return Err("invalid attestation format or fields");
    };
    if !stmt_entries.is_empty() {
        return Err("attStmt must be empty for none format");
    }
    let parsed = parse_auth_data(auth_data_raw)?;
    if !verify_rp_id_hash(&parsed, rp_id) {
        return Err("rpIdHash mismatch");
    }
    if !parsed.up || !parsed.uv || !parsed.at {
        return Err("user presence/verification or attested credential flag missing");
    }
    let cred_id = parsed.cred_id.ok_or("missing cred_id")?;
    let aaguid = parsed.aaguid.map(Uuid::from_bytes);
    let cose_key = parsed.cose_key.as_ref().ok_or("missing cose_key")?;
    let (_raw, spki_der) = cose_to_spki(cose_key)?;
    Ok(VerifiedAttestation {
        cred_id,
        aaguid,
        sign_count: i64::from(parsed.sign_count),
        spki_der,
        backup_eligible: parsed.be,
        backed_up: parsed.bs,
        uv: parsed.uv,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use p256::ecdsa::signature::Signer;
    use p256::ecdsa::SigningKey;

    #[test]
    fn config_from_enforces_https_except_localhost() {
        let prod = config_from("https://moa.qaredi.com/").unwrap();
        assert_eq!(prod.rp_id, "moa.qaredi.com");
        assert_eq!(prod.origin, "https://moa.qaredi.com");
        assert!(prod.is_https);

        let local = config_from("http://localhost:8080").unwrap();
        assert_eq!(local.rp_id, "localhost");
        assert_eq!(local.origin, "http://localhost:8080");
        assert!(!local.is_https);

        assert!(config_from("http://localhost:8080/tbox").is_none());
        assert!(config_from("http://localhost").is_none());
        assert!(config_from("http://192.168.0.10:8080").is_none());
        assert!(config_from("http://example.com").is_none());
    }

    #[test]
    fn cbor_rejects_duplicate_keys_and_trailing_bytes() {
        // {1: 2, 1: 3} -> a2 01 02 01 03
        assert!(cbor_decode(&[0xa2, 0x01, 0x02, 0x01, 0x03]).is_err());
        // {1: 2} with trailing byte -> a1 01 02 ff
        assert!(cbor_decode(&[0xa1, 0x01, 0x02, 0xff]).is_err());
        // {1: 2}
        let val = cbor_decode(&[0xa1, 0x01, 0x02]).unwrap();
        assert_eq!(val.map_get_int(1).and_then(CborVal::as_i64), Some(2));
    }

    #[test]
    fn verify_es256_cose_and_signature_roundtrip() {
        let sk = SigningKey::from_slice(&[7u8; 32]).unwrap();
        let vk = sk.verifying_key();
        let point = vk.to_encoded_point(false);
        let x = point.x().unwrap();
        let y = point.y().unwrap();
        let xb: &[u8] = x.as_ref();
        let yb: &[u8] = y.as_ref();
        let cose = CborVal::Map(vec![
            (CborKey::Int(1), CborVal::Int(2)),
            (CborKey::Int(3), CborVal::Int(-7)),
            (CborKey::Int(-1), CborVal::Int(1)),
            (CborKey::Int(-2), CborVal::Bytes(xb.to_vec())),
            (CborKey::Int(-3), CborVal::Bytes(yb.to_vec())),
        ]);
        let (raw, spki) = cose_to_spki(&cose).unwrap();
        assert_eq!(raw.len(), 65);

        let mut auth_data = Sha256::digest(b"moa.qaredi.com").to_vec();
        auth_data.push(0x05); // UP | UV
        auth_data.extend_from_slice(&42u32.to_be_bytes());
        let client_json = br#"{"type":"webauthn.get","challenge":"abc","origin":"https://moa.qaredi.com"}"#;
        let client_hash = Sha256::digest(client_json);
        let mut msg = auth_data.clone();
        msg.extend_from_slice(&client_hash);
        let sig: Signature = sk.sign(&msg);
        let der = sig.to_der();

        assert!(verify_signature(&spki, &auth_data, client_json, der.as_bytes()));
        assert!(!verify_signature(&spki, &auth_data, b"{}", der.as_bytes()));
    }
}

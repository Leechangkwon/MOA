#![forbid(unsafe_code)]

use std::collections::{BTreeMap, HashMap, HashSet};
use std::net::IpAddr;
use std::time::Duration;

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use chrono::{FixedOffset, TimeZone, Utc};
use reqwest::redirect::Policy;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::sensitive::scan_text_sensitive;

pub const MAX_MEDIA_BYTES: usize = 25 * 1024 * 1024;

const ALLOWED_IRIS_HOSTS: &[&str] = &[
    "localhost",
    "127.0.0.1",
    "::1",
    "redroid",
    "moa-redroid",
    "kakao-web-poc",
    "moa-kakao-web-poc",
    "host.docker.internal",
];

/// Validates that an Iris endpoint URL targets ONLY loopback, explicit Docker container names,
/// or RFC1918 private LAN addresses (never link-local, multicast, unspecified, or public IPs).
pub fn validate_iris_url(raw_url: &str) -> Result<String, String> {
    let clean = raw_url.trim().trim_end_matches('/');
    let parsed = reqwest::Url::parse(clean)
        .map_err(|_| "올바른 URL 형식이 아닙니다".to_string())?;
    let scheme = parsed.scheme();
    if scheme != "http" && scheme != "https" {
        return Err(format!("허용되지 않은 스킴입니다: {scheme}"));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("URL에 인증 정보를 포함할 수 없습니다".to_string());
    }
    let host_raw = parsed
        .host_str()
        .ok_or_else(|| "호스트가 비어 있습니다".to_string())?;
    let host = host_raw.trim_matches(|c| c == '[' || c == ']').to_ascii_lowercase();

    if ALLOWED_IRIS_HOSTS.contains(&host.as_str()) {
        return Ok(clean.to_string());
    }
    let ip: IpAddr = host
        .parse()
        .map_err(|_| format!("신뢰할 수 없는 Iris 호스트입니다: {host}"))?;
    match ip {
        IpAddr::V4(v4) => {
            if v4.is_link_local()
                || v4.is_multicast()
                || v4.is_unspecified()
                || v4.is_broadcast()
            {
                return Err(format!("차단된 IP 주소입니다: {host}"));
            }
            if v4.is_loopback() || v4.is_private() {
                return Ok(clean.to_string());
            }
            Err(format!("공인 IP는 Iris 대상으로 허용되지 않습니다: {host}"))
        }
        IpAddr::V6(v6) => {
            if v6.is_loopback() {
                return Ok(clean.to_string());
            }
            Err(format!("허용되지 않은 IPv6 주소입니다: {host}"))
        }
    }
}

/// Validates that a peer IP calling `/api/webhooks/iris` is loopback or RFC1918 Docker bridge.
pub fn is_allowed_iris_webhook_peer(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            (v4.is_loopback() || v4.is_private())
                && !v4.is_link_local()
                && !v4.is_unspecified()
        }
        IpAddr::V6(v6) => v6.is_loopback(),
    }
}

/// Strictly allowlists Kakao CDN URLs (`kakaocdn.net`, `*.kakaocdn.net`, `*.kakao.com`) for media proxy.
pub fn validate_kakao_cdn_url(raw_url: &str) -> Result<String, String> {
    let clean = raw_url.trim();
    let parsed = reqwest::Url::parse(clean)
        .map_err(|_| "올바른 미디어 URL이 아닙니다".to_string())?;
    let scheme = parsed.scheme();
    if scheme != "http" && scheme != "https" {
        return Err(format!("허용되지 않은 미디어 스킴: {scheme}"));
    }
    let host = parsed
        .host_str()
        .ok_or_else(|| "호스트 없음".to_string())?
        .to_ascii_lowercase();
    if host == "kakaocdn.net"
        || host.ends_with(".kakaocdn.net")
        || host.ends_with(".kakao.com")
    {
        return Ok(clean.to_string());
    }
    Err(format!("허용되지 않은 미디어 호스트: {host}"))
}

/// Validates Telegram Bot token format (`<digits>:<15+ token chars>`).
pub fn validate_telegram_token(raw: &str) -> Result<String, String> {
    let clean = raw.trim();
    let Some((id_part, secret_part)) = clean.split_once(':') else {
        return Err("텔레그램 봇 토큰 형식이 올바르지 않습니다 (<숫자>:<토큰>)".to_string());
    };
    if id_part.is_empty()
        || !id_part.bytes().all(|b| b.is_ascii_digit())
        || secret_part.len() < 15
        || !secret_part
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return Err("텔레그램 봇 토큰 형식이 올바르지 않습니다".to_string());
    }
    Ok(clean.to_string())
}

/// Masks any `bot<digits>:<token>` pattern before storing logs or returning errors.
pub fn mask_telegram_token(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let bytes = text.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if i + 4 < bytes.len()
            && &bytes[i..i + 3] == b"bot"
            && bytes[i + 3].is_ascii_digit()
        {
            let mut j = i + 3;
            while j < bytes.len() && bytes[j].is_ascii_digit() {
                j += 1;
            }
            if j < bytes.len() && bytes[j] == b':' {
                let mut k = j + 1;
                while k < bytes.len()
                    && (bytes[k].is_ascii_alphanumeric()
                        || bytes[k] == b'_'
                        || bytes[k] == b'-')
                {
                    k += 1;
                }
                if k > j + 10 {
                    out.push_str("bot***REDACTED***");
                    i = k;
                    continue;
                }
            }
        }
        let ch = text[i..].chars().next().unwrap_or(' ');
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// Blocks outbound messages/notes containing RRN (legacy check-digit OR post-2020 `YYMMDD-[1-4]XXXXXX`) or credit card numbers.
pub fn has_outbound_phi(text: &str) -> bool {
    let flags = scan_text_sensitive(text);
    if flags.contains_key("rrn") || flags.contains_key("card") {
        return true;
    }
    let b = text.as_bytes();
    if b.len() >= 14 {
        for i in 0..=b.len() - 14 {
            let prev_digit = i > 0 && b[i - 1].is_ascii_digit();
            let next_digit = i + 14 < b.len() && b[i + 14].is_ascii_digit();
            if !prev_digit
                && !next_digit
                && b[i..i + 6].iter().all(u8::is_ascii_digit)
                && b[i + 6] == b'-'
                && matches!(b[i + 7], b'1'..=b'4')
                && b[i + 8..i + 14].iter().all(u8::is_ascii_digit)
            {
                return true;
            }
        }
    }
    false
}

pub fn build_mhub_http_client(timeout_secs: u64) -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .redirect(Policy::none())
        .timeout(Duration::from_secs(timeout_secs))
        .user_agent("MOA-UnifiedMessengerHub/1.0")
        .build()
        .map_err(|_| "HTTP 클라이언트 초기화 실패".to_string())
}

pub fn normalize_epoch_seconds(val: Option<&Value>) -> i64 {
    let raw = match val {
        Some(Value::Number(n)) => n.as_i64().unwrap_or(0),
        Some(Value::String(s)) => s.trim().parse::<i64>().unwrap_or(0),
        _ => 0,
    };
    if raw <= 0 {
        return 0;
    }
    if raw > 10_000_000_000 {
        raw / 1000
    } else {
        raw
    }
}

pub fn epoch_to_kst_iso(ts: i64) -> String {
    if ts <= 0 {
        return Utc::now().to_rfc3339();
    }
    let Some(kst) = FixedOffset::east_opt(9 * 3600) else {
        return Utc::now().to_rfc3339();
    };
    match kst.timestamp_opt(ts, 0).single() {
        Some(dt) => dt.to_rfc3339(),
        None => Utc::now().to_rfc3339(),
    }
}

pub fn extract_links_from_text(text: &str) -> Vec<Value> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for tok in text.split_whitespace() {
        let trimmed = tok.trim_matches(|c: char| {
            matches!(c, '(' | ')' | '<' | '>' | '"' | '\'' | ',' | ';')
        });
        if (trimmed.starts_with("https://") || trimmed.starts_with("http://"))
            && trimmed.len() >= 10
            && seen.insert(trimmed.to_string())
        {
            out.push(json!({
                "kind": "link",
                "name": trimmed,
                "url": trimmed,
            }));
            if out.len() >= 8 {
                break;
            }
        }
    }
    out
}

fn parse_json_obj(val: Option<&Value>) -> serde_json::Map<String, Value> {
    match val {
        Some(Value::Object(m)) => m.clone(),
        Some(Value::String(s)) if s.trim().starts_with('{') => {
            serde_json::from_str::<Value>(s.trim())
                .ok()
                .and_then(|v| v.as_object().cloned())
                .unwrap_or_default()
        }
        _ => serde_json::Map::new(),
    }
}

fn is_clean_title(s: &str) -> bool {
    let t = s.trim();
    !t.is_empty()
        && !t.starts_with('{')
        && !t.starts_with('[')
        && !t.starts_with("http://")
        && !t.starts_with("https://")
}

fn extract_title_from_meta_val(val: &Value) -> String {
    match val {
        Value::String(s) => {
            let t = s.trim();
            if t.is_empty() {
                return String::new();
            }
            if t.starts_with('{') || t.starts_with('[') {
                if let Ok(parsed) = serde_json::from_str::<Value>(t) {
                    return extract_title_from_meta_val(&parsed);
                }
                return String::new();
            }
            if is_clean_title(t) {
                t.to_string()
            } else {
                String::new()
            }
        }
        Value::Object(m) => {
            if let Some(tp) = m.get("type").and_then(|v| v.as_i64()) {
                if tp != 3 && tp != 16 {
                    return String::new();
                }
            }
            for k in ["name", "title", "room_name", "content"] {
                if let Some(s) = m.get(k).and_then(|v| v.as_str()) {
                    if is_clean_title(s) {
                        return s.trim().to_string();
                    }
                }
            }
            String::new()
        }
        Value::Array(arr) => {
            for item in arr {
                if item.get("type").and_then(|v| v.as_i64()) == Some(3) {
                    let f = extract_title_from_meta_val(item);
                    if !f.is_empty() {
                        return f;
                    }
                }
            }
            for item in arr {
                if item.get("type").and_then(|v| v.as_i64()) == Some(16) {
                    if let Some(c) = item.get("content").and_then(|v| v.as_str()) {
                        if c.contains("liveon") {
                            continue;
                        }
                    }
                    let f = extract_title_from_meta_val(item);
                    if !f.is_empty() {
                        return f;
                    }
                }
            }
            for item in arr {
                if item.get("type").is_none() {
                    let f = extract_title_from_meta_val(item);
                    if !f.is_empty() {
                        return f;
                    }
                }
            }
            String::new()
        }
        _ => String::new(),
    }
}

pub fn humanize_kakao_feed_text(raw: &str) -> String {
    let s = raw.trim();
    if !s.starts_with('{') || !s.contains("\"feedType\"") {
        return raw.to_string();
    }
    let Ok(Value::Object(obj)) = serde_json::from_str::<Value>(s) else {
        return raw.to_string();
    };
    let ft = obj.get("feedType").and_then(|v| v.as_i64()).unwrap_or(-1);
    let nick = obj
        .get("member")
        .and_then(|m| m.get("nickName"))
        .and_then(|v| v.as_str())
        .or_else(|| {
            obj.get("members")
                .and_then(|m| m.as_array())
                .and_then(|a| a.first())
                .and_then(|m| m.get("nickName"))
                .and_then(|v| v.as_str())
        })
        .unwrap_or("")
        .trim();
    match ft {
        4 if !nick.is_empty() => format!("[시스템] {nick}님이 입장했습니다."),
        4 => "[시스템] 멤버 입장 알림".to_string(),
        2 if !nick.is_empty() => format!("[시스템] {nick}님이 나갔습니다."),
        2 => "[시스템] 멤버 퇴장 알림".to_string(),
        _ => obj
            .get("text")
            .and_then(|v| v.as_str())
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| "[시스템 알림]".to_string()),
    }
}

fn kakao_type_label(mt: &str) -> &'static str {
    match mt {
        "2" | "27" => "[사진]",
        "3" => "[동영상]",
        "4" | "5" | "24" => "[음성메시지]",
        "12" | "20" => "[이모티콘]",
        "18" => "[파일]",
        "26" => "[답장/미디어]",
        _ => "[미디어]",
    }
}

pub fn parse_kakao_attachments(
    mtype: &str,
    raw_attachment: Option<&Value>,
    raw_body: &str,
) -> (String, String, Vec<Value>) {
    let mt = mtype.trim();
    let mut body = raw_body.trim().to_string();
    let att = parse_json_obj(raw_attachment);
    let mut items: Vec<Value> = Vec::new();
    let mut norm_type = "text".to_string();

    match mt {
        "2" => {
            norm_type = "image".to_string();
            let url = att
                .get("url")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            let thumb = att
                .get("thumbnailUrl")
                .and_then(|v| v.as_str())
                .unwrap_or(url)
                .trim();
            if !url.is_empty() || !thumb.is_empty() {
                items.push(json!({
                    "kind": "image",
                    "name": att.get("name").and_then(|v| v.as_str()).unwrap_or("kakao_image.jpg"),
                    "mime": att.get("mt").and_then(|v| v.as_str()).unwrap_or("image/jpeg"),
                    "size": att.get("s").or_else(|| att.get("size")).and_then(|v| v.as_i64()).unwrap_or(0),
                    "url": if !url.is_empty() { url } else { thumb },
                    "thumb_url": if !thumb.is_empty() { thumb } else { url },
                }));
            }
            if body.is_empty() || body == "{}" || body == "사진" {
                body = "[사진]".to_string();
            }
        }
        "27" => {
            norm_type = "image_multiple".to_string();
            let urls = att
                .get("imageUrls")
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default();
            let thumbs = att
                .get("thumbnailUrls")
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default();
            let count = urls.len().max(thumbs.len());
            for i in 0..count {
                let u = urls
                    .get(i)
                    .and_then(|v| v.as_str())
                    .or_else(|| thumbs.get(i).and_then(|v| v.as_str()))
                    .unwrap_or("")
                    .trim();
                let tu = thumbs
                    .get(i)
                    .and_then(|v| v.as_str())
                    .unwrap_or(u)
                    .trim();
                if u.is_empty() && tu.is_empty() {
                    continue;
                }
                items.push(json!({
                    "kind": "image",
                    "name": format!("kakao_image_{}.jpg", i + 1),
                    "mime": "image/jpeg",
                    "url": if !u.is_empty() { u } else { tu },
                    "thumb_url": if !tu.is_empty() { tu } else { u },
                }));
            }
            if body.is_empty() || body == "{}" || body == "사진" {
                body = if items.is_empty() {
                    "[사진]".to_string()
                } else {
                    format!("[사진 {}장]", items.len())
                };
            }
        }
        "18" => {
            norm_type = "file".to_string();
            let fname = att
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("첨부파일")
                .trim();
            let url = att
                .get("url")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            if !url.is_empty() {
                items.push(json!({
                    "kind": "file",
                    "name": fname,
                    "mime": "application/octet-stream",
                    "size": att.get("size").or_else(|| att.get("s")).and_then(|v| v.as_i64()).unwrap_or(0),
                    "url": url,
                }));
            }
            if body.is_empty() || body == "{}" || body == "파일" {
                body = format!("[파일] {fname}");
            }
        }
        "3" => {
            norm_type = "video".to_string();
            let url = att
                .get("urlh")
                .or_else(|| att.get("url"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            if !url.is_empty() {
                items.push(json!({
                    "kind": "video",
                    "name": att.get("name").and_then(|v| v.as_str()).unwrap_or("kakao_video.mp4"),
                    "mime": "video/mp4",
                    "url": url,
                }));
            }
            if body.is_empty() || body == "{}" || body == "동영상" {
                body = "[동영상]".to_string();
            }
        }
        "4" | "5" | "24" => {
            norm_type = "audio".to_string();
            let url = att
                .get("url")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            if !url.is_empty() {
                items.push(json!({
                    "kind": "audio",
                    "name": att.get("name").and_then(|v| v.as_str()).unwrap_or("음성메시지.m4a"),
                    "mime": "audio/mp4",
                    "url": url,
                }));
            }
            if body.is_empty() || body == "{}" {
                body = kakao_type_label(mt).to_string();
            }
        }
        "26" => {
            norm_type = "reply".to_string();
            if let Some(src) = att.get("src_message").and_then(|v| v.as_str()) {
                let s = src.trim();
                if !s.is_empty() {
                    items.push(json!({
                        "kind": "reply",
                        "quote_sender": "",
                        "quote_text": s.chars().take(200).collect::<String>(),
                    }));
                }
            }
        }
        _ => {}
    }

    if matches!(mt, "1" | "26") {
        if let Some(urls) = att.get("urls").and_then(|v| v.as_array()) {
            let mut seen = HashSet::new();
            for ru in urls {
                if let Some(u) = ru.as_str().map(str::trim) {
                    let norm = if u.starts_with("http://") || u.starts_with("https://") {
                        u.to_string()
                    } else if u.contains('.') && !u.contains(' ') {
                        format!("https://{u}")
                    } else {
                        String::new()
                    };
                    if !norm.is_empty() && seen.insert(norm.clone()) {
                        items.push(json!({
                            "kind": "link",
                            "name": u,
                            "url": norm,
                        }));
                    }
                }
            }
        }
    }

    if body.is_empty() || body == "{}" {
        body = kakao_type_label(mt).to_string();
    }
    body = humanize_kakao_feed_text(&body);
    if items.is_empty() {
        items = extract_links_from_text(&body);
    }
    (norm_type, body, items)
}

pub fn classify_room_kind(row: &Value) -> String {
    let rtype = row.get("type").and_then(|v| v.as_str()).unwrap_or("").trim();
    let meta = row.get("meta").and_then(|v| v.as_str()).unwrap_or("");
    let link_id = row
        .get("link_id")
        .map(|v| match v {
            Value::String(s) => s.trim().to_string(),
            Value::Number(n) => n.to_string(),
            _ => String::new(),
        })
        .unwrap_or_default();

    if rtype == "MemoChat" {
        return "memo".to_string();
    }
    if meta.contains("warehouse") {
        return "team".to_string();
    }
    if (!link_id.is_empty() && link_id != "0" && link_id != "None" && link_id != "null")
        || matches!(rtype, "OD" | "OM")
    {
        return "open".to_string();
    }
    match rtype {
        "PlusChat" => "channel".to_string(),
        "MultiChat" => "group".to_string(),
        "DirectChat" => "direct".to_string(),
        _ => "group".to_string(),
    }
}

fn extract_kakao_favorite(raw: Option<&Value>) -> bool {
    let obj = parse_json_obj(raw);
    match obj.get("favorite") {
        Some(Value::Bool(b)) => *b,
        Some(Value::String(s)) => s.trim().eq_ignore_ascii_case("true"),
        _ => false,
    }
}

fn parse_member_ids(raw: Option<&Value>, bot_id: i64) -> Vec<i64> {
    let arr: Vec<Value> = match raw {
        Some(Value::Array(a)) => a.clone(),
        Some(Value::String(s)) if s.trim().starts_with('[') => {
            serde_json::from_str::<Vec<Value>>(s.trim()).unwrap_or_default()
        }
        _ => Vec::new(),
    };
    let mut out = Vec::new();
    for item in arr {
        let uid = match item {
            Value::Number(n) => n.as_i64().unwrap_or(0),
            Value::String(s) => s.trim().parse::<i64>().unwrap_or(0),
            _ => 0,
        };
        if uid > 0 && uid != bot_id && !out.contains(&uid) {
            out.push(uid);
        }
    }
    out
}

fn val_as_str(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.trim().to_string(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

fn val_as_i64(v: Option<&Value>) -> i64 {
    match v {
        Some(Value::Number(n)) => n.as_i64().unwrap_or(0),
        Some(Value::String(s)) => s.trim().parse::<i64>().unwrap_or(0),
        _ => 0,
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncedIrisRoom {
    pub room_id: String,
    pub room_name: String,
    pub room_kind: String,
    pub member_count: i32,
    pub last_preview: String,
    pub kakao_unread: i32,
    pub last_ts: i64,
    pub kakao_favorite: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncedIrisMessage {
    pub kakao_log_id: String,
    pub direction: String,
    pub sender: String,
    pub msg_type: String,
    pub body: String,
    pub attachments: Vec<Value>,
    pub msg_ts: i64,
}

// Static Iris SQLite query templates (executed on Redroid's Iris HTTP /query endpoint, NOT PostgreSQL)
const IRIS_SQL_FRIENDS: &str = "SELECT id, COALESCE(NULLIF(nickname, ''), name) AS display_name FROM db2.friends WHERE id IS NOT NULL LIMIT 1000";
const IRIS_SQL_ACTIVE_ROOMS: &str = "SELECT cr.id, cr.type, cr.active_member_ids, cr.active_members_count, cr.last_updated_at, cr.unread_count, cr.last_message, cr.private_meta, cr.meta, cr.link_id, ol.name AS open_link_name, cl.user_id AS last_uid, cl.type AS last_mtype, cl.message AS last_cipher, cl.v AS last_v, cl.created_at AS last_log_ts FROM chat_rooms cr LEFT JOIN db2.open_link ol ON ol.id = cr.link_id LEFT JOIN chat_logs cl ON cl.chat_id = cr.id AND cl.id = cr.last_log_id WHERE (cr.type != 'PlusChat' AND cr.last_log_id IS NOT NULL AND cr.last_log_id > 0) OR (cr.type = 'PlusChat' AND cr.id IN (SELECT id FROM chat_rooms WHERE type = 'PlusChat' AND last_log_id IS NOT NULL AND last_log_id > 0 ORDER BY last_updated_at DESC LIMIT 30)) ORDER BY cr.last_updated_at DESC, cr.id DESC LIMIT ?";
const IRIS_SQL_FALLBACK_ROOMS: &str = "SELECT id, type, last_message, private_meta, meta FROM chat_rooms ORDER BY id DESC LIMIT ?";
const IRIS_SQL_ROOM_LOGS: &str = "SELECT _id, user_id, type, message, attachment, created_at, v FROM chat_logs WHERE chat_id = ? AND (deleted_at IS NULL OR deleted_at = 0 OR deleted_at = '0') ORDER BY _id DESC LIMIT ?";

pub struct LiveIrisClient {
    base_url: String,
    http: reqwest::Client,
}

impl LiveIrisClient {
    pub fn new(raw_base_url: &str) -> Result<Self, String> {
        let base_url = validate_iris_url(raw_base_url)?;
        let http = build_mhub_http_client(18)?;
        Ok(Self { base_url, http })
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    async fn call_json(
        &self,
        method: reqwest::Method,
        path: &str,
        payload: Option<&Value>,
    ) -> Result<Value, String> {
        let url = format!("{}{}", self.base_url, path);
        let mut req = self
            .http
            .request(method, &url)
            .header("Accept", "application/json");
        if let Some(p) = payload {
            req = req
                .header("Content-Type", "application/json")
                .body(serde_json::to_string(p).unwrap_or_else(|_| "{}".to_string()));
        }
        let resp = req
            .send()
            .await
            .map_err(|e| format!("Iris 연결 실패: {e}"))?;
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        if status.is_redirection() {
            return Err("Iris 리다이렉트가 보안 정책으로 차단되었습니다".to_string());
        }
        if !status.is_success() {
            let short: String = text.chars().take(200).collect();
            return Err(format!("Iris HTTP {}: {short}", status.as_u16()));
        }
        if text.trim().is_empty() {
            return Ok(json!({}));
        }
        serde_json::from_str::<Value>(&text).map_err(|_| "Iris JSON 응답 파싱 실패".to_string())
    }

    pub async fn get_config(&self) -> Result<Value, String> {
        self.call_json(reqwest::Method::GET, "/config", None).await
    }

    pub async fn set_webhook_endpoint(&self, webhook_url: &str) -> Result<Value, String> {
        let safe_wh = validate_iris_url(webhook_url)?;
        let body = json!({ "endpoint": safe_wh });
        self.call_json(reqwest::Method::POST, "/config/endpoint", Some(&body))
            .await
    }

    pub async fn decrypt_text(
        &self,
        enc: i64,
        b64_ciphertext: &str,
        user_id: i64,
    ) -> Result<String, String> {
        let body = json!({
            "enc": enc,
            "b64_ciphertext": b64_ciphertext,
            "user_id": user_id,
        });
        let data = self
            .call_json(reqwest::Method::POST, "/decrypt", Some(&body))
            .await?;
        Ok(data
            .get("plain_text")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string())
    }

    pub async fn send_reply(
        &self,
        room_id: &str,
        msg_type: &str,
        data: Value,
    ) -> Result<Value, String> {
        let body = json!({
            "type": msg_type,
            "room": room_id,
            "data": data,
        });
        self.call_json(reqwest::Method::POST, "/reply", Some(&body))
            .await
    }

    async fn get_user_name(&self, uid: i64) -> String {
        if uid <= 0 {
            return String::new();
        }
        let path = format!("/user/name/{uid}");
        if let Ok(data) = self.call_json(reqwest::Method::GET, &path, None).await {
            if let Some(name) = data
                .get("payload")
                .and_then(|p| p.get("name"))
                .and_then(|v| v.as_str())
            {
                if is_clean_title(name) {
                    return name.trim().to_string();
                }
            }
        }
        String::new()
    }

    async fn preload_friend_names(&self) -> HashMap<i64, String> {
        let mut map = HashMap::new();
        let body = json!({ "query": IRIS_SQL_FRIENDS, "bind": [] });
        if let Ok(data) = self
            .call_json(reqwest::Method::POST, "/query", Some(&body))
            .await
        {
            if let Some(rows) = data.get("data").and_then(|v| v.as_array()) {
                for r in rows {
                    let uid = val_as_i64(r.get("id"));
                    let name = val_as_str(r.get("display_name"));
                    if uid > 0 && is_clean_title(&name) {
                        map.insert(uid, name);
                    }
                }
            }
        }
        map
    }

    pub async fn query_rooms(&self, limit: usize) -> Result<Vec<SyncedIrisRoom>, String> {
        let cfg = self.get_config().await.unwrap_or_else(|_| json!({}));
        let bot_id = val_as_i64(cfg.get("bot_id"));
        let bot_name = val_as_str(cfg.get("bot_name"));

        let mut iris_names: HashMap<String, String> = HashMap::new();
        if let Ok(rdata) = self
            .call_json(reqwest::Method::GET, "/rooms?limit=250", None)
            .await
        {
            if let Some(arr) = rdata.get("rooms").and_then(|v| v.as_array()) {
                for item in arr {
                    let rid = val_as_str(item.get("id"));
                    let rname = val_as_str(item.get("name"));
                    if !rid.is_empty() && rname != rid && rname != bot_name && is_clean_title(&rname)
                    {
                        iris_names.insert(rid, rname);
                    }
                }
            }
        }

        let lim_str = limit.clamp(1, 250).to_string();
        let active_body = json!({ "query": IRIS_SQL_ACTIVE_ROOMS, "bind": [lim_str] });
        let data = match self
            .call_json(reqwest::Method::POST, "/query", Some(&active_body))
            .await
        {
            Ok(d) => d,
            Err(_) => {
                let fb_body = json!({ "query": IRIS_SQL_FALLBACK_ROOMS, "bind": [lim_str] });
                self.call_json(reqwest::Method::POST, "/query", Some(&fb_body))
                    .await?
            }
        };

        let raw_rows = data
            .get("data")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();

        let mut user_cache = self.preload_friend_names().await;
        let mut lookup_budget = 60usize;
        let mut out = Vec::with_capacity(raw_rows.len());

        for row in &raw_rows {
            let rid = val_as_str(row.get("id"));
            if rid.is_empty() {
                continue;
            }
            let suffix = if rid.len() > 6 {
                &rid[rid.len() - 6..]
            } else {
                rid.as_str()
            };
            let kind = classify_room_kind(row);
            let non_bot = parse_member_ids(row.get("active_member_ids"), bot_id);
            let member_count = val_as_i64(row.get("active_members_count")).max(0) as i32;
            let explicit_title = row
                .get("private_meta")
                .map(extract_title_from_meta_val)
                .filter(|s| !s.is_empty())
                .or_else(|| {
                    row.get("meta")
                        .map(extract_title_from_meta_val)
                        .filter(|s| !s.is_empty())
                })
                .unwrap_or_default();
            let open_name = row
                .get("open_link_name")
                .map(extract_title_from_meta_val)
                .unwrap_or_default();
            let iris_name = iris_names.get(&rid).cloned().unwrap_or_default();

            // Resolve up to 3 member names if needed
            let mut member_names = Vec::new();
            if explicit_title.is_empty() && kind != "memo" {
                for &uid in non_bot.iter().take(3) {
                    if let Some(n) = user_cache.get(&uid) {
                        if !n.is_empty() {
                            member_names.push(n.clone());
                        }
                    } else if lookup_budget > 0 {
                        lookup_budget -= 1;
                        let fetched = self.get_user_name(uid).await;
                        user_cache.insert(uid, fetched.clone());
                        if !fetched.is_empty() {
                            member_names.push(fetched);
                        }
                    }
                }
            }

            let title = match kind.as_str() {
                "memo" => "나와의 채팅 (내 계정)".to_string(),
                "open" => {
                    let rtype = val_as_str(row.get("type"));
                    let one_on_one = rtype == "OD"
                        || rtype == "DirectChat"
                        || (non_bot.len() == 1 && member_count <= 2);
                    let base_open = [&open_name, &explicit_title, &iris_name]
                        .into_iter()
                        .find(|s| !s.is_empty())
                        .cloned()
                        .unwrap_or_default();
                    if one_on_one {
                        let peer = member_names.first().cloned().unwrap_or_default();
                        if !peer.is_empty() && !base_open.is_empty() && peer != base_open {
                            format!("{peer} · {base_open}")
                        } else if !peer.is_empty() {
                            peer
                        } else if !base_open.is_empty() {
                            base_open
                        } else {
                            format!("오픈채팅 ({suffix})")
                        }
                    } else if !base_open.is_empty() {
                        base_open
                    } else {
                        format!("오픈채팅 ({suffix})")
                    }
                }
                "team" | "group" => {
                    if !explicit_title.is_empty() {
                        explicit_title
                    } else if !member_names.is_empty() {
                        let joined = member_names.join(", ");
                        let total_others = non_bot.len().max((member_count - 1).max(0) as usize);
                        if total_others > member_names.len() {
                            format!("{joined} 외 {}명", total_others - member_names.len())
                        } else {
                            joined
                        }
                    } else if !iris_name.is_empty() {
                        iris_name
                    } else if kind == "team" {
                        format!("팀채팅 ({suffix})")
                    } else {
                        format!("단톡방 ({suffix})")
                    }
                }
                "direct" => {
                    if !explicit_title.is_empty() {
                        explicit_title
                    } else if let Some(peer) = member_names.first() {
                        peer.clone()
                    } else if !iris_name.is_empty() {
                        iris_name
                    } else {
                        format!("개인 대화 ({suffix})")
                    }
                }
                _ => [&explicit_title, &open_name, &iris_name]
                    .into_iter()
                    .find(|s| !s.is_empty())
                    .cloned()
                    .unwrap_or_else(|| format!("채널/방 ({suffix})")),
            };

            let last_ts = normalize_epoch_seconds(row.get("last_updated_at"))
                .max(normalize_epoch_seconds(row.get("last_log_ts")));
            let raw_cipher = val_as_str(row.get("last_cipher"));
            let preview: String = if !raw_cipher.is_empty() {
                let lv = parse_json_obj(row.get("last_v"));
                let l_uid = val_as_i64(row.get("last_uid"));
                let not_dec = lv
                    .get("notDecoded")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let mut text = raw_cipher.clone();
                if !not_dec && l_uid > 0 {
                    let enc = lv.get("enc").and_then(|v| v.as_i64()).unwrap_or(31);
                    if let Ok(dec) = self.decrypt_text(enc, &raw_cipher, l_uid).await {
                        if !dec.is_empty() {
                            text = dec;
                        }
                    }
                }
                let l_mt = val_as_str(row.get("last_mtype"));
                if text.trim().is_empty() || text.trim() == "{}" {
                    text = kakao_type_label(&l_mt).to_string();
                }
                humanize_kakao_feed_text(&text)
                    .replace('\n', " ")
                    .chars()
                    .take(120)
                    .collect()
            } else {
                let raw_lm = val_as_str(row.get("last_message"));
                let extracted = if raw_lm.starts_with('{') {
                    let obj = parse_json_obj(row.get("last_message"));
                    obj.get("message")
                        .or_else(|| obj.get("msg"))
                        .and_then(|v| v.as_str())
                        .unwrap_or(&raw_lm)
                        .to_string()
                } else {
                    raw_lm
                };
                humanize_kakao_feed_text(&extracted)
                    .replace('\n', " ")
                    .chars()
                    .take(120)
                    .collect()
            };

            out.push(SyncedIrisRoom {
                room_id: rid,
                room_name: title,
                room_kind: kind,
                member_count,
                last_preview: preview,
                kakao_unread: val_as_i64(row.get("unread_count")).max(0) as i32,
                last_ts,
                kakao_favorite: extract_kakao_favorite(row.get("private_meta")),
            });
        }

        Ok(out)
    }

    pub async fn fetch_room_messages(
        &self,
        room_id: &str,
        limit: usize,
    ) -> Result<Vec<SyncedIrisMessage>, String> {
        let rid = room_id.trim();
        if rid.is_empty() || !rid.bytes().all(|b| b.is_ascii_digit()) {
            return Ok(Vec::new());
        }
        let cfg = self.get_config().await.unwrap_or_else(|_| json!({}));
        let bot_id = val_as_i64(cfg.get("bot_id"));
        let lim = limit.clamp(1, 80);

        let path = format!("/chat/{rid}/messages?limit={lim}");
        if let Ok(cdata) = self.call_json(reqwest::Method::GET, &path, None).await {
            if let Some(items) = cdata
                .get("payload")
                .and_then(|p| p.get("items"))
                .and_then(|v| v.as_array())
            {
                let mut sorted: Vec<&Value> = items.iter().collect();
                sorted.sort_by_key(|it| val_as_i64(it.get("json").and_then(|j| j.get("_id"))));
                let mut res = Vec::new();
                for it in sorted {
                    let j = it.get("json").cloned().unwrap_or_else(|| json!({}));
                    let v_obj = parse_json_obj(j.get("v"));
                    let uid = val_as_i64(j.get("user_id"));
                    let is_mine = v_obj.get("isMine").and_then(|v| v.as_bool()).unwrap_or(false)
                        || (bot_id > 0 && uid == bot_id);
                    let mt = val_as_str(j.get("type"));
                    if mt == "0" {
                        continue;
                    }
                    let raw_body = val_as_str(it.get("msg").or_else(|| j.get("message")));
                    let (norm_type, body, atts) =
                        parse_kakao_attachments(&mt, j.get("attachment"), &raw_body);
                    let sender_raw = val_as_str(it.get("sender"));
                    let uid_s = uid.to_string();
                    let uid_tail = if uid_s.len() > 4 {
                        &uid_s[uid_s.len() - 4..]
                    } else {
                        uid_s.as_str()
                    };
                    let sender = if is_mine {
                        "나 (내 계정)".to_string()
                    } else if !sender_raw.is_empty() {
                        sender_raw
                    } else {
                        format!("참여자 ({uid_tail})")
                    };
                    res.push(SyncedIrisMessage {
                        kakao_log_id: val_as_str(j.get("_id")),
                        direction: if is_mine {
                            "outbound".to_string()
                        } else {
                            "inbound".to_string()
                        },
                        sender,
                        msg_type: norm_type,
                        body,
                        attachments: atts,
                        msg_ts: normalize_epoch_seconds(j.get("created_at")),
                    });
                }
                if !res.is_empty() {
                    return Ok(res);
                }
            }
        }

        // Fallback: direct SQLite query + /decrypt
        let qbody = json!({
            "query": IRIS_SQL_ROOM_LOGS,
            "bind": [rid, lim.to_string()],
        });
        let data = self
            .call_json(reqwest::Method::POST, "/query", Some(&qbody))
            .await?;
        let mut rows = data
            .get("data")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        rows.reverse();

        let mut out = Vec::new();
        for row in rows {
            let log_id = val_as_str(row.get("_id"));
            if log_id.is_empty() {
                continue;
            }
            let v_obj = parse_json_obj(row.get("v"));
            let uid = val_as_i64(row.get("user_id"));
            let is_mine = v_obj.get("isMine").and_then(|v| v.as_bool()).unwrap_or(false)
                || (bot_id > 0 && uid == bot_id);
            let mt = val_as_str(row.get("type"));
            if mt == "0" {
                continue;
            }
            let not_dec = v_obj
                .get("notDecoded")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let enc = v_obj.get("enc").and_then(|v| v.as_i64()).unwrap_or(31);
            let mut text = val_as_str(row.get("message"));
            if !text.is_empty() && !not_dec && uid > 0 {
                if let Ok(dec) = self.decrypt_text(enc, &text, uid).await {
                    if !dec.is_empty() {
                        text = dec;
                    }
                }
            }
            let mut raw_att_val = row.get("attachment").cloned();
            if let Some(Value::String(ref raw_att_s)) = raw_att_val {
                if !raw_att_s.trim().is_empty()
                    && !raw_att_s.trim().starts_with('{')
                    && !not_dec
                    && uid > 0
                {
                    if let Ok(dec_att) = self.decrypt_text(enc, raw_att_s, uid).await {
                        raw_att_val = Some(Value::String(dec_att));
                    }
                }
            }
            let (norm_type, body, atts) =
                parse_kakao_attachments(&mt, raw_att_val.as_ref(), &text);
            let uid_s = uid.to_string();
            let uid_tail = if uid_s.len() > 4 {
                &uid_s[uid_s.len() - 4..]
            } else {
                uid_s.as_str()
            };
            out.push(SyncedIrisMessage {
                kakao_log_id: log_id,
                direction: if is_mine {
                    "outbound".to_string()
                } else {
                    "inbound".to_string()
                },
                sender: if is_mine {
                    "나 (내 계정)".to_string()
                } else {
                    format!("참여자 ({uid_tail})")
                },
                msg_type: norm_type,
                body,
                attachments: atts,
                msg_ts: normalize_epoch_seconds(row.get("created_at")),
            });
        }
        Ok(out)
    }
}

pub struct TelegramBotClient {
    token: String,
    http: reqwest::Client,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ParsedTelegramUpdate {
    pub update_id: i64,
    pub room_id: String,
    pub room_name: String,
    pub room_kind: String,
    pub sender: String,
    pub msg_type: String,
    pub body: String,
    pub attachments: Vec<Value>,
    pub msg_ts: i64,
    pub external_msg_id: String,
}

impl TelegramBotClient {
    pub fn new(raw_token: &str) -> Result<Self, String> {
        let token = validate_telegram_token(raw_token)?;
        let http = build_mhub_http_client(20)?;
        Ok(Self { token, http })
    }

    async fn call_api(&self, method_name: &str, payload: Option<&Value>) -> Result<Value, String> {
        let url = format!("https://api.telegram.org/bot{}/{method_name}", self.token);
        let req = match payload {
            Some(p) => self
                .http
                .post(&url)
                .header("Content-Type", "application/json")
                .header("Accept", "application/json")
                .body(serde_json::to_string(p).unwrap_or_else(|_| "{}".to_string())),
            None => self.http.get(&url).header("Accept", "application/json"),
        };
        let resp = req
            .send()
            .await
            .map_err(|e| mask_telegram_token(&format!("텔레그램 API 연결 실패: {e}")))?;
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        if status.is_redirection() {
            return Err("텔레그램 리다이렉트가 차단되었습니다".to_string());
        }
        if !status.is_success() {
            let short: String = text.chars().take(200).collect();
            return Err(mask_telegram_token(&format!(
                "텔레그램 HTTP {}: {short}",
                status.as_u16()
            )));
        }
        let parsed: Value =
            serde_json::from_str(&text).map_err(|_| "텔레그램 JSON 파싱 실패".to_string())?;
        if !parsed.get("ok").and_then(|v| v.as_bool()).unwrap_or(false) {
            let desc = parsed
                .get("description")
                .and_then(|v| v.as_str())
                .unwrap_or("unknown");
            return Err(mask_telegram_token(&format!("텔레그램 API 오류: {desc}")));
        }
        Ok(parsed)
    }

    pub async fn get_me(&self) -> Result<Value, String> {
        let data = self.call_api("getMe", None).await?;
        Ok(data.get("result").cloned().unwrap_or_else(|| json!({})))
    }

    pub async fn get_updates(&self, offset: i64, limit: i64) -> Result<(Vec<Value>, i64), String> {
        let mut body = json!({
            "limit": limit.clamp(1, 100),
            "timeout": 0,
            "allowed_updates": ["message", "edited_message", "channel_post"],
        });
        if offset > 0 {
            body["offset"] = json!(offset);
        }
        let data = self.call_api("getUpdates", Some(&body)).await?;
        let arr = data
            .get("result")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        let mut next_offset = offset;
        for u in &arr {
            let uid = val_as_i64(u.get("update_id"));
            if uid >= next_offset {
                next_offset = uid + 1;
            }
        }
        Ok((arr, next_offset))
    }

    pub async fn send_text(&self, chat_id: &str, text: &str) -> Result<Value, String> {
        let body = json!({
            "chat_id": chat_id,
            "text": text,
        });
        self.call_api("sendMessage", Some(&body)).await
    }

    pub async fn download_file(&self, file_id: &str) -> Result<(Vec<u8>, String), String> {
        let body = json!({ "file_id": file_id });
        let info = self.call_api("getFile", Some(&body)).await?;
        let file_path = info
            .get("result")
            .and_then(|r| r.get("file_path"))
            .and_then(|v| v.as_str())
            .ok_or_else(|| "텔레그램 파일 경로가 없습니다".to_string())?;
        if file_path.contains("..") || file_path.starts_with('/') {
            return Err("잘못된 텔레그램 파일 경로".to_string());
        }
        let url = format!("https://api.telegram.org/file/bot{}/{file_path}", self.token);
        let resp = self
            .http
            .get(&url)
            .send()
            .await
            .map_err(|e| mask_telegram_token(&format!("텔레그램 파일 다운로드 실패: {e}")))?;
        if !resp.status().is_success() {
            return Err(format!("텔레그램 파일 HTTP {}", resp.status().as_u16()));
        }
        let mime = resp
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("application/octet-stream")
            .split(';')
            .next()
            .unwrap_or("application/octet-stream")
            .trim()
            .to_string();
        let bytes = resp
            .bytes()
            .await
            .map_err(|_| "텔레그램 파일 본문 읽기 실패".to_string())?;
        if bytes.len() > MAX_MEDIA_BYTES {
            return Err("첨부파일 크기가 25MB를 초과합니다".to_string());
        }
        Ok((bytes.to_vec(), mime))
    }
}

pub fn parse_telegram_update(upd: &Value) -> Option<ParsedTelegramUpdate> {
    let update_id = val_as_i64(upd.get("update_id"));
    let msg = upd
        .get("message")
        .or_else(|| upd.get("edited_message"))
        .or_else(|| upd.get("channel_post"))?;
    let chat = msg.get("chat")?;
    let chat_id = val_as_str(chat.get("id"));
    if chat_id.is_empty() {
        return None;
    }
    let chat_type = val_as_str(chat.get("type"));
    let room_kind = match chat_type.as_str() {
        "private" => "direct",
        "channel" => "channel",
        _ => "group",
    }
    .to_string();
    let title = val_as_str(chat.get("title"));
    let first = val_as_str(chat.get("first_name"));
    let uname = val_as_str(chat.get("username"));
    let room_name = if !title.is_empty() {
        title
    } else if !first.is_empty() {
        first
    } else if !uname.is_empty() {
        format!("@{uname}")
    } else {
        format!("텔레그램 ({chat_id})")
    };

    let from = msg.get("from");
    let sender = {
        let f = val_as_str(from.and_then(|u| u.get("first_name")));
        let l = val_as_str(from.and_then(|u| u.get("last_name")));
        let u = val_as_str(from.and_then(|u| u.get("username")));
        let full = format!("{f} {l}").trim().to_string();
        if !full.is_empty() {
            full
        } else if !u.is_empty() {
            format!("@{u}")
        } else {
            room_name.clone()
        }
    };

    let mut body = val_as_str(msg.get("text").or_else(|| msg.get("caption")));
    let mut msg_type = "text".to_string();
    let mut atts = Vec::new();

    if let Some(photos) = msg.get("photo").and_then(|v| v.as_array()) {
        if let Some(best) = photos.last() {
            let fid = val_as_str(best.get("file_id"));
            if !fid.is_empty() {
                msg_type = "image".to_string();
                atts.push(json!({
                    "kind": "image",
                    "name": "telegram_photo.jpg",
                    "mime": "image/jpeg",
                    "size": val_as_i64(best.get("file_size")),
                    "url": format!("tgfile://{fid}"),
                }));
                if body.is_empty() {
                    body = "[사진]".to_string();
                }
            }
        }
    } else if let Some(doc) = msg.get("document") {
        let fid = val_as_str(doc.get("file_id"));
        let fname = val_as_str(doc.get("file_name"));
        let name = if fname.is_empty() {
            "telegram_file.bin".to_string()
        } else {
            fname
        };
        if !fid.is_empty() {
            msg_type = "file".to_string();
            atts.push(json!({
                "kind": "file",
                "name": name,
                "mime": val_as_str(doc.get("mime_type")),
                "size": val_as_i64(doc.get("file_size")),
                "url": format!("tgfile://{fid}"),
            }));
            if body.is_empty() {
                body = format!("[파일] {name}");
            }
        }
    }

    if atts.is_empty() {
        atts = extract_links_from_text(&body);
    }
    if body.is_empty() {
        return None;
    }

    Some(ParsedTelegramUpdate {
        update_id,
        room_id: chat_id,
        room_name,
        room_kind,
        sender,
        msg_type,
        body,
        attachments: atts,
        msg_ts: normalize_epoch_seconds(msg.get("date")),
        external_msg_id: val_as_str(msg.get("message_id")),
    })
}

/// 1x1 transparent PNG bytes for safe mock image preview.
pub const MOCK_PNG_1X1_B64: &str =
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+X2dIAAAAASUVORK5CYII=";

pub fn mock_png_bytes() -> Vec<u8> {
    STANDARD.decode(MOCK_PNG_1X1_B64).unwrap_or_default()
}

pub fn mock_pdf_bytes() -> Vec<u8> {
    b"%PDF-1.4\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n2 0 obj << /Type /Pages /Kids [] /Count 0 >> endobj\n%%EOF\n".to_vec()
}

pub fn build_telegram_archive_markdown(
    chat_title: &str,
    entries: &[(String, String, String)],
) -> String {
    let mut lines = vec![
        format!("# 텔레그램 실시간 아카이브 — {chat_title}"),
        format!("수집 메시지 {}건", entries.len()),
        String::new(),
    ];
    let mut by_day: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (ts, spk, txt) in entries {
        let day = ts.chars().take(10).collect::<String>();
        by_day
            .entry(if day.is_empty() {
                "날짜미상".to_string()
            } else {
                day
            })
            .or_default()
            .push(format!("- [{ts}] {spk}: {txt}"));
    }
    for (day, items) in by_day {
        lines.push(format!("## {day}"));
        for it in items {
            lines.push(it);
        }
        lines.push(String::new());
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iris_url_guard_allows_loopback_docker_rfc1918_and_blocks_public_or_link_local() {
        assert!(validate_iris_url("http://127.0.0.1:3000").is_ok());
        assert!(validate_iris_url("http://moa-redroid:3000/").is_ok());
        assert!(validate_iris_url("http://172.18.0.2:3000").is_ok());
        assert!(validate_iris_url("http://192.168.0.10:3000").is_ok());
        assert!(validate_iris_url("http://169.254.169.254/latest/meta-data").is_err());
        assert!(validate_iris_url("https://8.8.8.8:3000").is_err());
        assert!(validate_iris_url("https://evil.example.com").is_err());
        assert!(validate_iris_url("file:///etc/passwd").is_err());
    }

    #[test]
    fn kakao_cdn_guard_enforces_strict_host_suffix() {
        assert!(validate_kakao_cdn_url("https://dn-m.talk.kakao.com/abc.jpg").is_ok());
        assert!(validate_kakao_cdn_url("https://t1.kakaocdn.net/thumb/1.png").is_ok());
        assert!(validate_kakao_cdn_url("http://127.0.0.1:8080/secret").is_err());
        assert!(validate_kakao_cdn_url("https://kakaocdn.net.evil.com/x.png").is_err());
    }

    #[test]
    fn telegram_token_validation_and_redaction() {
        let tok = "123456789:ABCdefGHIjklMNOpqrsTUVwxyz_12345";
        assert!(validate_telegram_token(tok).is_ok());
        assert!(validate_telegram_token("badtoken").is_err());
        let leaked = format!("https://api.telegram.org/bot{tok}/getMe");
        let masked = mask_telegram_token(&leaked);
        assert!(!masked.contains("ABCdef"));
        assert!(masked.contains("bot***REDACTED***"));
    }

    #[test]
    fn outbound_phi_blocks_valid_rrn_and_allows_normal_business_text() {
        assert!(has_outbound_phi("환자 주민번호 900101-1234568 확인"));
        assert!(has_outbound_phi("신규 발급 주민번호 220101-3111111 확인"));
        assert!(!has_outbound_phi("2026년 11월 기공료 합계 1,769,250,256원 보고드립니다."));
    }

    #[test]
    fn humanizes_kakao_feed_json_and_extracts_links() {
        let feed = r#"{"feedType":4,"member":{"nickName":"이창권"}}"#;
        assert_eq!(humanize_kakao_feed_text(feed), "[시스템] 이창권님이 입장했습니다.");
        let links = extract_links_from_text("문서 링크 https://moa.qaredi.com/atlas/ 확인");
        assert_eq!(links.len(), 1);
    }
}

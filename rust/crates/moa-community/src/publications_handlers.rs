use std::collections::HashSet;
use std::fmt::Write as _;

use axum::body::Bytes;
use axum::extract::{Extension, Path as AxumPath, State};
use axum::http::header::{
    HeaderMap, HeaderName, HeaderValue, CACHE_CONTROL, CONTENT_SECURITY_POLICY, CONTENT_TYPE,
    REFERRER_POLICY,
};
use axum::http::StatusCode;
use axum::response::{Html, IntoResponse, Json, Response};
use chrono::{DateTime, Duration as ChronoDuration, NaiveDate, Utc};
use hmac::{Hmac, Mac};
use rand::rngs::OsRng;
use rand::RngCore;
use serde::Serialize;
use serde_json::{json, Map, Value};
use sha2::Sha256;
use sqlx::{FromRow, PgPool};
use uuid::Uuid;

use moa_core::authz::can_admin;
use moa_core::search_text::index_text;
use moa_core::security::{constant_time_eq, random_hex_token, sha256_hex};
use moa_core::RequestContext;
use moa_web::assets::asset_url;
use moa_web::html::escape_html;

use crate::authz::{
    decide_page_manage, decide_web_publish, AuthUser, CODE_INVALID_TARGET, MSG_BAD_REQUEST,
    MSG_FORBIDDEN, MSG_NOT_FOUND,
};
use crate::boards_handlers::{to_auth_page_row, to_auth_user};
use crate::comments_notify::community_notify;
use crate::context::{
    audit_community, bad_req, community_schema_ready, json_err, parse_pos_num, parse_uuid_str,
    require_community, CommunityState,
};
use crate::doc::is_uuid_lower;
use crate::doc_render::{render_doc_html, PublicLinkEntry, RenderContext, SyncedEntry};
use crate::shared_sql::{
    community_authz, community_embed_hosts_allowed, community_next_position, community_page_row,
    community_page_row_by_id, community_rewrite_derived, doc::extract_doc,
};

type HmacSha256 = Hmac<Sha256>;

const X_ROBOTS_TAG: HeaderName = HeaderName::from_static("x-robots-tag");
const PUBLIC_CSP: &str = "default-src 'none'; style-src 'self'; img-src 'self'; form-action 'self'; base-uri 'none'; frame-ancestors 'none'";
const MAX_PUBLIC_FORM_BYTES: usize = 65_536;
const MAX_DB_ROWS: i64 = 5000;

#[derive(Debug, Serialize, FromRow)]
struct WebPublicationListRow {
    id: i64,
    page_id: Uuid,
    title: String,
    creator: Option<String>,
    created_at: DateTime<Utc>,
    expires_at: Option<DateTime<Utc>>,
    revoked_at: Option<DateTime<Utc>>,
    allow_index: bool,
    view_count: i32,
    last_viewed_at: Option<DateTime<Utc>>,
}

#[derive(Debug, FromRow)]
struct PublicPublicationRow {
    id: i64,
    page_id: i64,
    allow_index: bool,
}

#[derive(Debug, FromRow)]
struct PublicPageRow {
    id: i64,
    public_id: Uuid,
    title: String,
    doc: Value,
    display_name: Option<String>,
}

#[derive(Debug, FromRow)]
struct PublicDatabaseRow {
    id: i64,
    page_id: i64,
    schema: Value,
    views: Value,
}

#[derive(Debug, FromRow)]
struct DbPageTargetRow {
    id: i64,
    space_id: i64,
    author_id: Option<i64>,
    space_kind: String,
    space_owner_user_id: Option<i64>,
}

#[derive(Debug, FromRow)]
struct SyncedSourceRow {
    page_id: i64,
    blocks: Value,
    deleted_at: Option<DateTime<Utc>>,
    page_uuid: Uuid,
    page_deleted: Option<DateTime<Utc>>,
}

fn hmac_sha256_hex(secret: &str, data: &str) -> String {
    let mut mac =
        HmacSha256::new_from_slice(secret.as_bytes()).expect("HMAC accepts keys of any size");
    mac.update(data.as_bytes());
    hex::encode(mac.finalize().into_bytes())
}

fn apply_public_headers(mut resp: Response, include_robots_noindex: bool) -> Response {
    let h = resp.headers_mut();
    h.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert(REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    h.insert(
        CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(PUBLIC_CSP),
    );
    if include_robots_noindex {
        h.insert(X_ROBOTS_TAG, HeaderValue::from_static("noindex, nofollow"));
    } else {
        h.remove(X_ROBOTS_TAG);
    }
    resp
}

fn public_missing() -> Response {
    apply_public_headers(json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND), true)
}

fn public_rate_limited() -> Response {
    apply_public_headers(
        json_err(StatusCode::TOO_MANY_REQUESTS, "잠시 후 다시 시도해 주세요"),
        true,
    )
}

fn public_html_response(status: StatusCode, body: String, allow_index: bool) -> Response {
    let mut resp = (status, Html(body)).into_response();
    resp.headers_mut().insert(
        CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    apply_public_headers(resp, !allow_index)
}

fn is_valid_pub_token(token: &str) -> bool {
    token.len() == 43
        && token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn generate_pub_token() -> String {
    let mut buf = [0u8; 32];
    OsRng.fill_bytes(&mut buf);
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;
    use base64::Engine;
    URL_SAFE_NO_PAD.encode(buf)
}

fn check_allowed_keys(obj: &Map<String, Value>, allowed: &[&str]) -> bool {
    obj.keys().all(|k| allowed.contains(&k.as_str()))
}

async fn subtree_live_ids(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    page_id: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "WITH RECURSIVE down AS ( \
            SELECT p.id, 0 AS lvl FROM community.pages p \
             WHERE p.id = $1 AND p.deleted_at IS NULL \
            UNION ALL \
            SELECT c.id, d.lvl + 1 FROM community.pages c \
              JOIN down d ON c.parent_page_id = d.id \
             WHERE c.deleted_at IS NULL AND d.lvl < 16 \
         ) \
         SELECT id FROM down ORDER BY lvl, id LIMIT 5000",
    )
    .bind(page_id)
    .fetch_all(&mut **tx)
    .await
}

async fn resolve_publication(
    pool: &PgPool,
    token: &str,
) -> Result<Option<PublicPublicationRow>, sqlx::Error> {
    if !is_valid_pub_token(token) {
        return Ok(None);
    }
    let hash = sha256_hex(token.as_bytes());
    sqlx::query_as::<_, PublicPublicationRow>(
        "SELECT w.id, w.page_id, w.allow_index \
           FROM community.web_publications w \
           JOIN community.pages p ON p.id = w.page_id \
           JOIN community.spaces s ON s.id = p.space_id \
          WHERE w.token_hash = $1 \
            AND w.revoked_at IS NULL \
            AND (w.expires_at IS NULL OR w.expires_at > now()) \
            AND p.deleted_at IS NULL \
            AND s.web_publish_allowed",
    )
    .bind(hash)
    .fetch_optional(pool)
    .await
}

async fn resolve_publication_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    token: &str,
) -> Result<Option<PublicPublicationRow>, sqlx::Error> {
    if !is_valid_pub_token(token) {
        return Ok(None);
    }
    let hash = sha256_hex(token.as_bytes());
    sqlx::query_as::<_, PublicPublicationRow>(
        "SELECT w.id, w.page_id, w.allow_index \
           FROM community.web_publications w \
           JOIN community.pages p ON p.id = w.page_id \
           JOIN community.spaces s ON s.id = p.space_id \
          WHERE w.token_hash = $1 \
            AND w.revoked_at IS NULL \
            AND (w.expires_at IS NULL OR w.expires_at > now()) \
            AND p.deleted_at IS NULL \
            AND s.web_publish_allowed",
    )
    .bind(hash)
    .fetch_optional(&mut **tx)
    .await
}

async fn check_public_rate(
    pool: &PgPool,
    app_secret: &str,
    key: &str,
    seconds: i64,
    limit: i32,
) -> Result<bool, sqlx::Error> {
    let bucket = Utc::now().timestamp().div_euclid(seconds);
    let key_hash = hmac_sha256_hex(app_secret, key);
    let hits: i32 = sqlx::query_scalar(
        "INSERT INTO community.public_rate_buckets (key_hash, bucket, hits) \
         VALUES ($1, $2, 1) \
         ON CONFLICT (key_hash) DO UPDATE \
           SET bucket = EXCLUDED.bucket, \
               hits = CASE \
                   WHEN community.public_rate_buckets.bucket = EXCLUDED.bucket \
                   THEN community.public_rate_buckets.hits + 1 \
                   ELSE 1 \
               END \
         RETURNING hits",
    )
    .bind(key_hash)
    .bind(bucket)
    .fetch_one(pool)
    .await?;
    Ok(hits <= limit)
}

async fn check_public_rate_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    app_secret: &str,
    key: &str,
    seconds: i64,
    limit: i32,
) -> Result<bool, sqlx::Error> {
    let bucket = Utc::now().timestamp().div_euclid(seconds);
    let key_hash = hmac_sha256_hex(app_secret, key);
    let hits: i32 = sqlx::query_scalar(
        "INSERT INTO community.public_rate_buckets (key_hash, bucket, hits) \
         VALUES ($1, $2, 1) \
         ON CONFLICT (key_hash) DO UPDATE \
           SET bucket = EXCLUDED.bucket, \
               hits = CASE \
                   WHEN community.public_rate_buckets.bucket = EXCLUDED.bucket \
                   THEN community.public_rate_buckets.hits + 1 \
                   ELSE 1 \
               END \
         RETURNING hits",
    )
    .bind(key_hash)
    .bind(bucket)
    .fetch_one(&mut **tx)
    .await?;
    Ok(hits <= limit)
}

fn find_public_form_view(views: &Value, view_id: &str) -> Option<Value> {
    let arr = views.as_array()?;
    for v in arr {
        let is_match = v.get("id").and_then(Value::as_str) == Some(view_id)
            && v.get("type").and_then(Value::as_str) == Some("form")
            && v.get("public").and_then(Value::as_bool) == Some(true)
            && v.get("open").and_then(Value::as_bool) == Some(true);
        if is_match {
            return Some(v.clone());
        }
    }
    None
}

async fn resolve_public_form(
    pool: &PgPool,
    page_id: i64,
    view_id: &str,
) -> Result<Option<(PublicDatabaseRow, Value)>, sqlx::Error> {
    let Some(db_row) = sqlx::query_as::<_, PublicDatabaseRow>(
        "SELECT d.id, d.page_id, d.schema, d.views \
           FROM community.databases d \
           JOIN community.pages p ON p.id = d.page_id \
          WHERE d.page_id = $1",
    )
    .bind(page_id)
    .fetch_optional(pool)
    .await?
    else {
        return Ok(None);
    };
    Ok(find_public_form_view(&db_row.views, view_id).map(|v| (db_row, v)))
}

async fn resolve_public_form_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    page_id: i64,
    view_id: &str,
) -> Result<Option<(PublicDatabaseRow, Value)>, sqlx::Error> {
    let Some(db_row) = sqlx::query_as::<_, PublicDatabaseRow>(
        "SELECT d.id, d.page_id, d.schema, d.views \
           FROM community.databases d \
           JOIN community.pages p ON p.id = d.page_id \
          WHERE d.page_id = $1",
    )
    .bind(page_id)
    .fetch_optional(&mut **tx)
    .await?
    else {
        return Ok(None);
    };
    Ok(find_public_form_view(&db_row.views, view_id).map(|v| (db_row, v)))
}

fn sign_public_form(pub_id: i64, view_id: &str, app_secret: &str) -> String {
    let exp = Utc::now().timestamp() + 1800;
    let nonce = random_hex_token(24);
    let body = format!("{exp}.{nonce}");
    let msg = format!("{pub_id}.{view_id}.{body}");
    let mac = hmac_sha256_hex(app_secret, &msg);
    format!("{body}.{mac}")
}

fn verify_public_form_sig_syntax(pub_id: i64, view_id: &str, sig: &str, app_secret: &str) -> bool {
    let mut parts = sig.split('.');
    let Some(exp_str) = parts.next() else {
        return false;
    };
    let Some(nonce) = parts.next() else {
        return false;
    };
    let Some(mac) = parts.next() else {
        return false;
    };
    if parts.next().is_some() {
        return false;
    }
    if exp_str.len() != 10 || !exp_str.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    if nonce.len() != 48 || !nonce.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return false;
    }
    if mac.len() != 64 || !mac.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return false;
    }
    let Ok(exp) = exp_str.parse::<i64>() else {
        return false;
    };
    let now = Utc::now().timestamp();
    if exp < now || exp > now + 1800 {
        return false;
    }
    let expected = hmac_sha256_hex(app_secret, &format!("{pub_id}.{view_id}.{exp_str}.{nonce}"));
    constant_time_eq(&expected, mac)
}

fn find_schema_prop<'a>(schema: &'a [Value], key: &str) -> Option<&'a Map<String, Value>> {
    for item in schema {
        if let Some(obj) = item.as_object() {
            if obj.get("key").and_then(Value::as_str) == Some(key) {
                return Some(obj);
            }
        }
    }
    None
}

fn schema_list(schema_val: &Value) -> Vec<Value> {
    schema_val.as_array().cloned().unwrap_or_default()
}

fn is_disallowed_text_char(c: char, allow_newline: bool) -> bool {
    if allow_newline && c == '\n' {
        return false;
    }
    c.is_control()
        || matches!(
            c,
            '\u{200B}'..='\u{200F}'
                | '\u{2028}'..='\u{202F}'
                | '\u{2060}'..='\u{206F}'
                | '\u{FEFF}'
        )
}

fn clean_date_value(raw: &Value) -> Option<String> {
    let s = raw.as_str()?;
    let bytes = s.as_bytes();
    if bytes.len() != 10 && bytes.len() != 16 {
        return None;
    }
    if bytes[4] != b'-' || bytes[7] != b'-' {
        return None;
    }
    let y: i32 = s[0..4].parse().ok()?;
    let m: u32 = s[5..7].parse().ok()?;
    let d: u32 = s[8..10].parse().ok()?;
    NaiveDate::from_ymd_opt(y, m, d)?;
    if bytes.len() == 16 {
        if bytes[10] != b'T' || bytes[13] != b':' {
            return None;
        }
        let hh: u32 = s[11..13].parse().ok()?;
        let mm: u32 = s[14..16].parse().ok()?;
        if hh > 23 || mm > 59 {
            return None;
        }
    }
    Some(s.to_string())
}

fn prop_options(prop: &Map<String, Value>) -> Vec<String> {
    prop.get("options")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|o| {
                    if let Some(s) = o.as_str() {
                        Some(s.to_string())
                    } else if let Some(obj) = o.as_object() {
                        obj.get("id")
                            .or_else(|| obj.get("name"))
                            .and_then(Value::as_str)
                            .map(str::to_string)
                    } else {
                        None
                    }
                })
                .collect()
        })
        .unwrap_or_default()
}

fn clean_form_prop_value(prop_type: &str, prop: Option<&Map<String, Value>>, val: &Value) -> Result<Option<Value>, ()> {
    if val.is_null() {
        return Ok(None);
    }
    match prop_type {
        "text" => {
            let s = val.as_str().ok_or(())?;
            if s.chars().count() > 2000 || s.chars().any(|c| is_disallowed_text_char(c, true)) {
                return Err(());
            }
            if s.trim().is_empty() {
                Ok(None)
            } else {
                Ok(Some(Value::String(s.to_string())))
            }
        }
        "number" => {
            let n = val.as_f64().ok_or(())?;
            if !n.is_finite() || n.abs() > 1e15 {
                return Err(());
            }
            Ok(Some(val.clone()))
        }
        "checkbox" => {
            let b = val.as_bool().ok_or(())?;
            Ok(Some(Value::Bool(b)))
        }
        "date" => {
            let obj = val.as_object().ok_or(())?;
            if !check_allowed_keys(obj, &["start", "end"]) {
                return Err(());
            }
            let start = clean_date_value(obj.get("start").ok_or(())?).ok_or(())?;
            let end = match obj.get("end") {
                None | Some(Value::Null) => None,
                Some(ev) => {
                    let es = clean_date_value(ev).ok_or(())?;
                    if es < start {
                        return Err(());
                    }
                    Some(es)
                }
            };
            let mut out = Map::new();
            out.insert("start".to_string(), Value::String(start));
            if let Some(es) = end {
                out.insert("end".to_string(), Value::String(es));
            }
            Ok(Some(Value::Object(out)))
        }
        "select" => {
            let s = val.as_str().ok_or(())?;
            let opts = prop.map(prop_options).unwrap_or_default();
            if !opts.iter().any(|o| o == s) {
                return Err(());
            }
            Ok(Some(Value::String(s.to_string())))
        }
        "multi_select" => {
            let arr = val.as_array().ok_or(())?;
            if arr.len() > 20 {
                return Err(());
            }
            let opts = prop.map(prop_options).unwrap_or_default();
            let mut out = Vec::new();
            for item in arr {
                let s = item.as_str().ok_or(())?;
                if !opts.iter().any(|o| o == s) || out.iter().any(|x: &String| x == s) {
                    return Err(());
                }
                out.push(s.to_string());
            }
            if out.is_empty() {
                Ok(None)
            } else {
                Ok(Some(Value::Array(
                    out.into_iter().map(Value::String).collect(),
                )))
            }
        }
        _ => Err(()),
    }
}

fn validate_public_form_values(
    view: &Value,
    schema: &[Value],
    values: &Map<String, Value>,
) -> Result<(String, Map<String, Value>), ()> {
    let questions = view
        .get("questions")
        .and_then(Value::as_array)
        .ok_or(())?;
    let mut allowed_props: HashSet<&str> = HashSet::new();
    for q in questions {
        let key = q
            .as_str()
            .or_else(|| q.get("prop").and_then(Value::as_str))
            .ok_or(())?;
        allowed_props.insert(key);
    }
    for k in values.keys() {
        if !allowed_props.contains(k.as_str()) {
            return Err(());
        }
    }

    let mut clean = Map::new();
    let mut title: Option<String> = None;

    for q in questions {
        let (key, required, show_if) = if let Some(s) = q.as_str() {
            (s, false, None)
        } else if let Some(obj) = q.as_object() {
            let k = obj.get("prop").and_then(Value::as_str).ok_or(())?;
            let req = obj.get("required").and_then(Value::as_bool).unwrap_or(false);
            (k, req, obj.get("show_if").and_then(Value::as_object))
        } else {
            return Err(());
        };

        if let Some(cond) = show_if {
            let cond_prop = cond.get("prop").and_then(Value::as_str).ok_or(())?;
            let equals_val = cond.get("equals").ok_or(())?;
            if clean.get(cond_prop) != Some(equals_val) {
                continue;
            }
        }

        let (ptype, prop_map): (&str, Option<&Map<String, Value>>) = if key == "title" {
            ("text", None)
        } else {
            let p = find_schema_prop(schema, key).ok_or(())?;
            let t = p.get("type").and_then(Value::as_str).ok_or(())?;
            (t, Some(p))
        };
        if !matches!(
            ptype,
            "text" | "number" | "checkbox" | "date" | "select" | "multi_select"
        ) {
            return Err(());
        }

        let raw_val = values.get(key).unwrap_or(&Value::Null);
        let answer = clean_form_prop_value(ptype, prop_map, raw_val)?;
        if required && answer.is_none() {
            return Err(());
        }
        let Some(ans) = answer else {
            continue;
        };
        if key == "title" {
            let s = ans.as_str().ok_or(())?;
            let trimmed = s.trim();
            if trimmed.chars().count() > 200 || s.chars().any(|c| is_disallowed_text_char(c, false)) {
                return Err(());
            }
            title = Some(trimmed.to_string());
        } else {
            clean.insert(key.to_string(), ans);
        }
    }

    let final_title = title.unwrap_or_else(|| {
        let now_seoul = Utc::now().with_timezone(&chrono::FixedOffset::east_opt(9 * 3600).unwrap());
        format!("응답 – {}", now_seoul.format("%Y-%m-%d %H:%M"))
    });
    Ok((final_title, clean))
}

fn percent_decode_form(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
        } else if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(h), Some(l)) = (
                (bytes[i + 1] as char).to_digit(16),
                (bytes[i + 2] as char).to_digit(16),
            ) {
                out.push(((h << 4) | l) as u8);
                i += 3;
                continue;
            }
            out.push(bytes[i]);
            i += 1;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn parse_urlencoded_form(raw: &[u8]) -> Result<(Option<String>, Map<String, Value>), ()> {
    let text = std::str::from_utf8(raw).map_err(|_| ())?;
    let mut signature: Option<String> = None;
    let mut values = Map::new();
    let mut has_values = false;

    for pair in text.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (k_raw, v_raw) = pair.split_once('=').unwrap_or((pair, ""));
        let k = percent_decode_form(k_raw);
        let v = percent_decode_form(v_raw);
        if k == "signature" {
            signature = Some(v);
        } else if let Some(rest) = k.strip_prefix("values[") {
            if let Some(key) = rest.strip_suffix("][]") {
                has_values = true;
                let entry = values
                    .entry(key.to_string())
                    .or_insert_with(|| Value::Array(Vec::new()));
                if let Some(arr) = entry.as_array_mut() {
                    arr.push(Value::String(v));
                }
            } else if let Some(key) = rest.strip_suffix(']') {
                if key.contains('[') || key.contains(']') {
                    return Err(());
                }
                has_values = true;
                values.insert(key.to_string(), Value::String(v));
            } else {
                return Err(());
            }
        } else {
            return Err(());
        }
    }

    if !has_values {
        return Err(());
    }
    Ok((signature, values))
}

async fn build_public_sync_map(
    pool: &PgPool,
    doc_val: &Value,
    public_page_ids: &[i64],
) -> Result<std::collections::HashMap<String, SyncedEntry>, sqlx::Error> {
    let mut ids = Vec::new();
    fn walk_blocks(blocks: &[Value], out: &mut Vec<String>) {
        for b in blocks {
            if b.get("type").and_then(Value::as_str) == Some("synced_ref") {
                if let Some(sid) = b.get("source_id").and_then(Value::as_str) {
                    if !out.iter().any(|x| x == sid) {
                        out.push(sid.to_string());
                    }
                }
            }
            if let Some(children) = b.get("children").and_then(Value::as_array) {
                walk_blocks(children, out);
            }
        }
    }
    if let Some(blocks) = doc_val.get("blocks").and_then(Value::as_array) {
        walk_blocks(blocks, &mut ids);
    }

    let mut map = std::collections::HashMap::new();
    for raw_id in ids.into_iter().take(20) {
        let Some(uuid) = parse_uuid_str(&raw_id) else {
            map.insert(
                raw_id,
                SyncedEntry {
                    blocks: None,
                    message: "원본 없음".to_string(),
                    page_id: None,
                },
            );
            continue;
        };
        let row = sqlx::query_as::<_, SyncedSourceRow>(
            "SELECT s.page_id, s.blocks, s.deleted_at, p.public_id AS page_uuid, p.deleted_at AS page_deleted \
               FROM community.synced_sources s \
               JOIN community.pages p ON p.id = s.page_id \
              WHERE s.public_id = $1",
        )
        .bind(uuid)
        .fetch_optional(pool)
        .await?;
        let Some(r) = row else {
            map.insert(
                raw_id,
                SyncedEntry {
                    blocks: None,
                    message: "원본 없음".to_string(),
                    page_id: None,
                },
            );
            continue;
        };
        if !public_page_ids.contains(&r.page_id) {
            map.insert(
                raw_id,
                SyncedEntry {
                    blocks: None,
                    message: "볼 수 없는 원본".to_string(),
                    page_id: None,
                },
            );
            continue;
        }
        if r.page_deleted.is_some() {
            map.insert(
                raw_id,
                SyncedEntry {
                    blocks: None,
                    message: "원본이 삭제됨".to_string(),
                    page_id: None,
                },
            );
            continue;
        }
        if r.deleted_at.is_some() {
            map.insert(
                raw_id,
                SyncedEntry {
                    blocks: None,
                    message: "원본 없음".to_string(),
                    page_id: None,
                },
            );
            continue;
        }
        let blocks: Option<Vec<Value>> = serde_json::from_value(r.blocks).ok();
        map.insert(
            raw_id,
            SyncedEntry {
                blocks,
                message: String::new(),
                page_id: Some(r.page_uuid.to_string()),
            },
        );
    }
    Ok(map)
}

/// Lists web publications created by the current user (`GET /community/api/me/web-publications`).
pub async fn me_web_publications(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.read",
        "GET /api/me/web-publications",
        false,
        false,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    list_web_publications_inner(&state, session.user.id, false).await
}

/// Lists all web publications for administrators (`GET /community/api/admin/web-publications`).
pub async fn admin_web_publications(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "role:Admin",
        "GET /api/admin/web-publications",
        false,
        false,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    list_web_publications_inner(&state, session.user.id, true).await
}

async fn list_web_publications_inner(
    state: &CommunityState,
    user_id: i64,
    is_admin: bool,
) -> Response {
    let rows = match sqlx::query_as::<_, WebPublicationListRow>(
        "SELECT w.id, p.public_id AS page_id, p.title, u.display_name AS creator, \
                w.created_at, w.expires_at, w.revoked_at, w.allow_index, w.view_count, w.last_viewed_at \
           FROM community.web_publications w \
           JOIN community.pages p ON p.id = w.page_id \
           JOIN public.users u ON u.id = w.created_by \
          WHERE ($1 OR w.created_by = $2) \
          ORDER BY w.id DESC \
          LIMIT 500",
    )
    .bind(is_admin)
    .bind(user_id)
    .fetch_all(state.db.pool())
    .await
    {
        Ok(r) => r,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    (StatusCode::OK, Json(json!({ "publications": rows }))).into_response()
}

/// Creates a public web publication link for a page (`POST /community/api/pages/{id}/web-publish`).
pub async fn pages_web_publish_create(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(id_str): AxumPath<String>,
    body: Result<Json<Value>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.write",
        "POST /api/pages/{id}/web-publish",
        false,
        true,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let Some(page_uuid) = parse_uuid_str(&id_str) else {
        return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND);
    };

    let Ok(Json(val)) = body else {
        return bad_req(MSG_BAD_REQUEST);
    };
    let Some(obj) = val.as_object() else {
        return bad_req(MSG_BAD_REQUEST);
    };
    if !check_allowed_keys(
        obj,
        &["children", "expires_days", "allow_index", "confirm_public"],
    ) {
        return bad_req(MSG_BAD_REQUEST);
    }

    let expires_days: Option<i64> = match obj.get("expires_days") {
        None => Some(30),
        Some(Value::Null) => None,
        Some(v) => match v.as_i64() {
            Some(d) if matches!(d, 7 | 30 | 90) => Some(d),
            _ => return bad_req(MSG_BAD_REQUEST),
        },
    };

    let children_raw = match obj.get("children") {
        None => Vec::new(),
        Some(v) => match v.as_array() {
            Some(arr) if arr.len() <= 200 => arr.clone(),
            _ => return bad_req(MSG_BAD_REQUEST),
        },
    };
    let mut children_uuids = Vec::new();
    for item in &children_raw {
        let Some(s) = item.as_str() else {
            return bad_req(MSG_BAD_REQUEST);
        };
        if !is_uuid_lower(s) {
            return bad_req(MSG_BAD_REQUEST);
        }
        let Some(u) = parse_uuid_str(s) else {
            return bad_req(MSG_BAD_REQUEST);
        };
        if !children_uuids.contains(&u) {
            children_uuids.push(u);
        }
    }

    let allow_index = match obj.get("allow_index") {
        None => false,
        Some(v) => match v.as_bool() {
            Some(b) => b,
            None => return bad_req(MSG_BAD_REQUEST),
        },
    };
    if allow_index && !(can_admin(&session.user.role) && session.reauth_fresh) {
        return json_err(StatusCode::FORBIDDEN, MSG_FORBIDDEN);
    }

    let confirm_public = obj
        .get("confirm_public")
        .and_then(Value::as_bool)
        .unwrap_or(false);

    let pool = state.db.pool();
    let mut tx = match pool.begin().await {
        Ok(t) => t,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let locked_id: Option<i64> =
        match sqlx::query_scalar("SELECT id FROM community.pages WHERE public_id = $1 FOR UPDATE")
            .bind(page_uuid)
            .fetch_optional(&mut *tx)
            .await
        {
            Ok(id) => id,
            Err(_) => {
                let _ = tx.rollback().await;
                return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
            }
        };
    let Some(page_id) = locked_id else {
        let _ = tx.rollback().await;
        return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND);
    };

    let page = match community_page_row_by_id(&mut *tx, page_id, &session.user, false, false, false)
        .await
    {
        Ok(Some(p)) => p,
        Ok(None) => {
            let _ = tx.rollback().await;
            return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND);
        }
        Err(_) => {
            let _ = tx.rollback().await;
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
        }
    };

    let auth_u = AuthUser {
        reauth_fresh: session.reauth_fresh,
        ..to_auth_user(&session.user)
    };
    let auth_row = to_auth_page_row(&page);
    let (ok, code) = decide_web_publish(&auth_u, &auth_row);
    if !ok {
        let _ = tx.rollback().await;
        return if code == CODE_INVALID_TARGET {
            bad_req(MSG_BAD_REQUEST)
        } else {
            json_err(StatusCode::FORBIDDEN, MSG_FORBIDDEN)
        };
    }

    let desc = match subtree_live_ids(&mut tx, page.id).await {
        Ok(d) => d,
        Err(_) => {
            let _ = tx.rollback().await;
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
        }
    };

    let mut page_ids = vec![page.id];
    let mut needs_confirm = matches!(
        community_authz::base_visibility(&page),
        Some("private") | Some("team")
    );

    for child_uuid in children_uuids {
        let child_row = match community_page_row(pool, child_uuid, &session.user).await {
            Ok(Some(c)) => c,
            Ok(None) => {
                let _ = tx.rollback().await;
                return bad_req(MSG_BAD_REQUEST);
            }
            Err(_) => {
                let _ = tx.rollback().await;
                return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
            }
        };
        let child_auth = to_auth_page_row(&child_row);
        if !desc.contains(&child_row.id) || !decide_web_publish(&auth_u, &child_auth).0 {
            let _ = tx.rollback().await;
            return bad_req(MSG_BAD_REQUEST);
        }
        if !page_ids.contains(&child_row.id) {
            page_ids.push(child_row.id);
        }
        if matches!(
            community_authz::base_visibility(&child_row),
            Some("private") | Some("team")
        ) {
            needs_confirm = true;
        }
    }

    if needs_confirm && !confirm_public {
        let _ = tx.rollback().await;
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": "이 페이지의 내용을 로그인 없이 공개합니다. 공개를 확인해 주세요",
                "reason": "confirmation_required"
            })),
        )
            .into_response();
    }

    let token = generate_pub_token();
    let token_hash = sha256_hex(token.as_bytes());
    let expires_at = expires_days.map(|d| Utc::now() + ChronoDuration::days(d));

    let pub_id: i64 = match sqlx::query_scalar(
        "INSERT INTO community.web_publications (token_hash, page_id, created_by, expires_at, allow_index) \
         VALUES ($1, $2, $3, $4, $5) \
         RETURNING id",
    )
    .bind(&token_hash)
    .bind(page.id)
    .bind(session.user.id)
    .bind(expires_at)
    .bind(allow_index)
    .fetch_one(&mut *tx)
    .await
    {
        Ok(id) => id,
        Err(_) => {
            let _ = tx.rollback().await;
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
        }
    };

    for pid in &page_ids {
        if sqlx::query(
            "INSERT INTO community.web_publication_pages (publication_id, page_id) VALUES ($1, $2)",
        )
        .bind(pub_id)
        .bind(pid)
        .execute(&mut *tx)
        .await
        .is_err()
        {
            let _ = tx.rollback().await;
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
        }
    }

    if tx.commit().await.is_err() {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    audit_community(
        &state,
        &ctx,
        Some(&session.user),
        "page.web_publish",
        Some("system"),
        Some(page.id),
        None,
        "allow",
        None,
        Some(&json!({ "publication_id": pub_id, "pages": page_ids.len() })),
        "웹 공개 주소 생성",
    )
    .await;

    (
        StatusCode::CREATED,
        Json(json!({
            "id": pub_id,
            "url": format!("/community/pub/{token}"),
            "expires_at": expires_at.map(|t| t.to_rfc3339()),
        })),
    )
        .into_response()
}

/// Revokes an existing web publication (`DELETE /community/api/pages/{id}/web-publish/{num}`).
/// Uses `UPDATE ... SET revoked_at = COALESCE(revoked_at, now())` because `tbox_app` lacks `DELETE`.
pub async fn pages_web_publish_revoke(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath((id_str, num_str)): AxumPath<(String, String)>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.write",
        "DELETE /api/pages/{id}/web-publish/{num}",
        false,
        true,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let (Some(page_uuid), Some(pub_id)) = (parse_uuid_str(&id_str), parse_pos_num(&num_str))
    else {
        return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND);
    };

    let pool = state.db.pool();
    let mut tx = match pool.begin().await {
        Ok(t) => t,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let locked_id: Option<i64> =
        match sqlx::query_scalar("SELECT id FROM community.pages WHERE public_id = $1 FOR UPDATE")
            .bind(page_uuid)
            .fetch_optional(&mut *tx)
            .await
        {
            Ok(id) => id,
            Err(_) => {
                let _ = tx.rollback().await;
                return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
            }
        };
    let Some(page_id) = locked_id else {
        let _ = tx.rollback().await;
        return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND);
    };

    let page = match community_page_row_by_id(&mut *tx, page_id, &session.user, false, false, false)
        .await
    {
        Ok(Some(p)) => p,
        Ok(None) => {
            let _ = tx.rollback().await;
            return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND);
        }
        Err(_) => {
            let _ = tx.rollback().await;
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
        }
    };

    #[derive(FromRow)]
    struct PubLockRow {
        id: i64,
        created_by: i64,
    }
    let pub_row = match sqlx::query_as::<_, PubLockRow>(
        "SELECT id, created_by FROM community.web_publications WHERE id = $1 AND page_id = $2 FOR UPDATE",
    )
    .bind(pub_id)
    .bind(page.id)
    .fetch_optional(&mut *tx)
    .await
    {
        Ok(Some(r)) => r,
        Ok(None) => {
            let _ = tx.rollback().await;
            return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND);
        }
        Err(_) => {
            let _ = tx.rollback().await;
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
        }
    };

    let is_admin_fresh = can_admin(&session.user.role) && session.reauth_fresh;
    let auth_u = AuthUser {
        reauth_fresh: session.reauth_fresh,
        ..to_auth_user(&session.user)
    };
    let auth_row = to_auth_page_row(&page);
    if !is_admin_fresh
        && pub_row.created_by != session.user.id
        && !decide_page_manage(&auth_u, &auth_row).0
    {
        let _ = tx.rollback().await;
        return json_err(StatusCode::FORBIDDEN, MSG_FORBIDDEN);
    }

    if sqlx::query(
        "UPDATE community.web_publications \
            SET revoked_at = COALESCE(revoked_at, now()), revoked_by = $1 \
          WHERE id = $2",
    )
    .bind(session.user.id)
    .bind(pub_row.id)
    .execute(&mut *tx)
    .await
    .is_err()
    {
        let _ = tx.rollback().await;
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    if tx.commit().await.is_err() {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    audit_community(
        &state,
        &ctx,
        Some(&session.user),
        "page.web_unpublish",
        Some("system"),
        Some(page.id),
        None,
        "allow",
        None,
        None,
        "웹 공개 회수",
    )
    .await;

    (StatusCode::OK, Json(json!({ "ok": true }))).into_response()
}

/// Updates search-index allowance on a web publication (`PATCH /community/api/pages/{id}/web-publish/{num}`).
pub async fn pages_web_publish_patch(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath((id_str, num_str)): AxumPath<(String, String)>,
    body: Result<Json<Value>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "role:Admin",
        "PATCH /api/pages/{id}/web-publish/{num}",
        false,
        true,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    if !(can_admin(&session.user.role) && session.reauth_fresh) {
        return json_err(StatusCode::FORBIDDEN, MSG_FORBIDDEN);
    }

    let (Some(page_uuid), Some(pub_id)) = (parse_uuid_str(&id_str), parse_pos_num(&num_str))
    else {
        return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND);
    };

    let Ok(Json(val)) = body else {
        return bad_req(MSG_BAD_REQUEST);
    };
    let Some(obj) = val.as_object() else {
        return bad_req(MSG_BAD_REQUEST);
    };
    if !check_allowed_keys(obj, &["allow_index"]) {
        return bad_req(MSG_BAD_REQUEST);
    }
    let Some(allow_index) = obj.get("allow_index").and_then(Value::as_bool) else {
        return bad_req(MSG_BAD_REQUEST);
    };

    let pool = state.db.pool();
    let mut tx = match pool.begin().await {
        Ok(t) => t,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let locked_id: Option<i64> =
        match sqlx::query_scalar("SELECT id FROM community.pages WHERE public_id = $1 FOR UPDATE")
            .bind(page_uuid)
            .fetch_optional(&mut *tx)
            .await
        {
            Ok(id) => id,
            Err(_) => {
                let _ = tx.rollback().await;
                return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
            }
        };
    let Some(page_id) = locked_id else {
        let _ = tx.rollback().await;
        return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND);
    };

    let page = match community_page_row_by_id(&mut *tx, page_id, &session.user, false, false, false)
        .await
    {
        Ok(Some(p)) => p,
        Ok(None) => {
            let _ = tx.rollback().await;
            return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND);
        }
        Err(_) => {
            let _ = tx.rollback().await;
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
        }
    };

    let exists: Option<i64> = match sqlx::query_scalar(
        "SELECT id FROM community.web_publications WHERE id = $1 AND page_id = $2 FOR UPDATE",
    )
    .bind(pub_id)
    .bind(page.id)
    .fetch_optional(&mut *tx)
    .await
    {
        Ok(v) => v,
        Err(_) => {
            let _ = tx.rollback().await;
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
        }
    };
    let Some(locked_pub_id) = exists else {
        let _ = tx.rollback().await;
        return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND);
    };

    if sqlx::query("UPDATE community.web_publications SET allow_index = $1 WHERE id = $2")
        .bind(allow_index)
        .bind(locked_pub_id)
        .execute(&mut *tx)
        .await
        .is_err()
    {
        let _ = tx.rollback().await;
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    if tx.commit().await.is_err() {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    audit_community(
        &state,
        &ctx,
        Some(&session.user),
        "page.web_publish",
        Some("system"),
        Some(page.id),
        None,
        "allow",
        None,
        Some(&json!({ "allow_index": allow_index })),
        "웹 공개 색인 허용 변경",
    )
    .await;

    (StatusCode::OK, Json(json!({ "ok": true }))).into_response()
}

/// Toggles `web_publish_allowed` on a community space (`PATCH /community/api/spaces/{num}/web-publish`).
pub async fn space_web_publish_patch(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(num_str): AxumPath<String>,
    body: Result<Json<Value>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "role:Admin",
        "PATCH /api/spaces/{num}/web-publish",
        false,
        true,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let Some(space_id) = parse_pos_num(&num_str) else {
        return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND);
    };

    let Ok(Json(val)) = body else {
        return bad_req(MSG_BAD_REQUEST);
    };
    let Some(obj) = val.as_object() else {
        return bad_req(MSG_BAD_REQUEST);
    };
    if !check_allowed_keys(obj, &["allowed"]) {
        return bad_req(MSG_BAD_REQUEST);
    }
    let Some(allowed) = obj.get("allowed").and_then(Value::as_bool) else {
        return bad_req(MSG_BAD_REQUEST);
    };

    let mut tx = match state.db.pool().begin().await {
        Ok(t) => t,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let res = match sqlx::query("UPDATE community.spaces SET web_publish_allowed = $1 WHERE id = $2")
        .bind(allowed)
        .bind(space_id)
        .execute(&mut *tx)
        .await
    {
        Ok(r) => r,
        Err(_) => {
            let _ = tx.rollback().await;
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
        }
    };
    if res.rows_affected() == 0 {
        let _ = tx.rollback().await;
        return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND);
    }

    if tx.commit().await.is_err() {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    audit_community(
        &state,
        &ctx,
        Some(&session.user),
        "space.web_publish",
        Some("system"),
        Some(space_id),
        None,
        "allow",
        None,
        Some(&json!({ "allowed": allowed })),
        "공간 웹 공개 허용 설정 변경",
    )
    .await;

    (StatusCode::OK, Json(json!({ "ok": true }))).into_response()
}

/// Renders the root page of a public web publication (`GET /community/pub/{pubtoken}`).
pub async fn pub_view_root(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    AxumPath(pubtoken): AxumPath<String>,
) -> Response {
    pub_view_inner(&state, &ctx, &pubtoken, None).await
}

/// Renders a specific page inside a public web publication (`GET /community/pub/{pubtoken}/p/{id}`).
pub async fn pub_view_page(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    AxumPath((pubtoken, page_id_str)): AxumPath<(String, String)>,
) -> Response {
    pub_view_inner(&state, &ctx, &pubtoken, Some(&page_id_str)).await
}

async fn pub_view_inner(
    state: &CommunityState,
    ctx: &RequestContext,
    pubtoken: &str,
    target_page_str: Option<&str>,
) -> Response {
    if !community_schema_ready(state).await {
        return public_missing();
    }
    let pool = state.db.pool();
    let Some(pub_row) = resolve_publication(pool, pubtoken).await.ok().flatten() else {
        return public_missing();
    };

    let target_uuid = match target_page_str {
        Some(s) => match parse_uuid_str(s) {
            Some(u) => Some(u),
            None => return public_missing(),
        },
        None => None,
    };

    let pages = match sqlx::query_as::<_, PublicPageRow>(
        "SELECT p.id, p.public_id, p.title, p.doc, u.display_name \
           FROM community.web_publication_pages wp \
           JOIN community.pages p ON p.id = wp.page_id \
           JOIN community.spaces s ON s.id = p.space_id \
           LEFT JOIN public.users u ON u.id = p.author_id \
          WHERE wp.publication_id = $1 \
            AND p.deleted_at IS NULL \
            AND s.web_publish_allowed \
          ORDER BY CASE WHEN p.id = $2 THEN 0 ELSE 1 END, p.position, p.id",
    )
    .bind(pub_row.id)
    .bind(pub_row.page_id)
    .fetch_all(pool)
    .await
    {
        Ok(p) => p,
        Err(_) => return public_missing(),
    };

    let target_page = pages.iter().find(|p| match target_uuid {
        Some(u) => p.public_id == u,
        None => p.id == pub_row.page_id,
    });
    let Some(page) = target_page else {
        return public_missing();
    };

    let client_ip = ctx.client_ip.as_deref().unwrap_or("");
    let rate_key = format!("view:{client_ip}");
    if !matches!(
        check_public_rate(pool, &state.config.app_secret, &rate_key, 60, 60).await,
        Ok(true)
    ) {
        return public_rate_limited();
    }

    let mut tx = match pool.begin().await {
        Ok(t) => t,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };
    if sqlx::query(
        "UPDATE community.web_publications SET view_count = view_count + 1, last_viewed_at = now() WHERE id = $1",
    )
    .bind(pub_row.id)
    .execute(&mut *tx)
    .await
    .is_err()
    {
        let _ = tx.rollback().await;
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    let audit_key = format!("audit:{}:{client_ip}", pub_row.id);
    let should_audit = matches!(
        check_public_rate_tx(&mut tx, &state.config.app_secret, &audit_key, 3600, 1).await,
        Ok(true)
    );
    if tx.commit().await.is_err() {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    if should_audit {
        audit_community(
            state,
            ctx,
            None,
            "pub.view",
            Some("system"),
            Some(pub_row.id),
            None,
            "allow",
            None,
            None,
            "웹 공개 페이지 조회",
        )
        .await;
    }

    let app_url = state.config.app_url.trim_end_matches('/');
    let mut public_links = std::collections::HashMap::new();
    let mut nav_links = String::new();
    let mut page_ids = Vec::with_capacity(pages.len());
    for p in &pages {
        let uuid_str = p.public_id.to_string();
        let url = format!("{app_url}/community/pub/{pubtoken}/p/{uuid_str}");
        if pages.len() > 1 {
            let _ = write!(
                nav_links,
                "<li><a href=\"{}\">{}</a></li>",
                escape_html(&url),
                escape_html(&p.title)
            );
        }
        public_links.insert(
            uuid_str,
            PublicLinkEntry {
                title: p.title.clone(),
                url,
            },
        );
        page_ids.push(p.id);
    }

    let synced = build_public_sync_map(pool, &page.doc, &page_ids)
        .await
        .unwrap_or_default();
    let embed_domains = community_embed_hosts_allowed(pool)
        .await
        .unwrap_or_default();

    let render_ctx = RenderContext {
        public: true,
        public_links,
        synced,
        embed_domains,
        ..Default::default()
    };
    let rendered_doc = render_doc_html(&page.doc, &render_ctx);

    let fav = escape_html(&asset_url(&state.config.public_assets_dir, "moa-favicon.svg"));
    let app_css = escape_html(&asset_url(&state.config.public_assets_dir, "app.css"));
    let comm_css = escape_html(&asset_url(
        &state.config.public_assets_dir,
        "community/community.css",
    ));
    let robots_meta = if pub_row.allow_index {
        ""
    } else {
        r#"<meta name="robots" content="noindex, nofollow">"#
    };
    let nav_html = if pages.len() > 1 {
        format!(r#"<nav aria-label="공개 페이지"><ul>{nav_links}</ul></nav>"#)
    } else {
        String::new()
    };

    let html = format!(
        "<!doctype html><html lang=\"ko\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">{robots_meta}<title>{title} · 모아</title><link rel=\"icon\" type=\"image/svg+xml\" href=\"{fav}\"><link rel=\"stylesheet\" href=\"{app_css}\"><link rel=\"stylesheet\" href=\"{comm_css}\"></head><body><main class=\"main\">{nav_html}<article><h1>{title}</h1><p class=\"muted\">{author}</p>{rendered_doc}</article><footer class=\"muted\">모아에서 공개한 페이지</footer></main></body></html>",
        title = escape_html(&page.title),
        author = escape_html(page.display_name.as_deref().unwrap_or("")),
    );

    public_html_response(StatusCode::OK, html, pub_row.allow_index)
}

/// Renders a public form associated with a published database (`GET /community/pub/{pubtoken}/form/{viewid}`).
pub async fn pub_form_view(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    AxumPath((pubtoken, view_id)): AxumPath<(String, String)>,
) -> Response {
    if !community_schema_ready(&state).await {
        return public_missing();
    }
    let pool = state.db.pool();
    let Some(pub_row) = resolve_publication(pool, &pubtoken).await.ok().flatten() else {
        return public_missing();
    };
    let Some((db_row, view)) = resolve_public_form(pool, pub_row.page_id, &view_id)
        .await
        .ok()
        .flatten()
    else {
        return public_missing();
    };

    let client_ip = ctx.client_ip.as_deref().unwrap_or("");
    let rate_key = format!("form:{client_ip}");
    if !matches!(
        check_public_rate(pool, &state.config.app_secret, &rate_key, 60, 60).await,
        Ok(true)
    ) {
        return public_rate_limited();
    }

    let schema = schema_list(&db_row.schema);
    let sig = sign_public_form(pub_row.id, &view_id, &state.config.app_secret);
    let view_name = view
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or("공개 폼");
    let action_url = format!("/community/pub/{pubtoken}/form/{view_id}/submit");

    let mut fields_html = String::new();
    if let Some(questions) = view.get("questions").and_then(Value::as_array) {
        for q in questions {
            let (key, required, has_show_if) = if let Some(s) = q.as_str() {
                (s, false, false)
            } else if let Some(obj) = q.as_object() {
                let Some(k) = obj.get("prop").and_then(Value::as_str) else {
                    continue;
                };
                let req = obj.get("required").and_then(Value::as_bool).unwrap_or(false);
                (k, req, obj.get("show_if").is_some())
            } else {
                continue;
            };

            let (ptype, pname, options): (&str, &str, Vec<String>) = if key == "title" {
                ("text", "제목", Vec::new())
            } else {
                let Some(p) = find_schema_prop(&schema, key) else {
                    continue;
                };
                let Some(t) = p.get("type").and_then(Value::as_str) else {
                    continue;
                };
                let name = p.get("name").and_then(Value::as_str).unwrap_or(key);
                (t, name, prop_options(p))
            };

            if !matches!(
                ptype,
                "text" | "number" | "checkbox" | "date" | "select" | "multi_select"
            ) {
                continue;
            }

            let mut label = format!("{pname}{}", if required { " (필수)" } else { "" });
            if has_show_if {
                label.push_str(" · 조건에 해당할 때만 응답");
            }
            let _ = write!(
                fields_html,
                "<label class=\"field\"><span class=\"field__label\">{}</span>",
                escape_html(&label)
            );
            if ptype == "select" || ptype == "multi_select" {
                let is_multi = ptype == "multi_select";
                let _ = write!(
                    fields_html,
                    "<select name=\"values[{}]{}\"{}>{}",
                    escape_html(key),
                    if is_multi { "[]" } else { "" },
                    if is_multi { " multiple" } else { "" },
                    if is_multi {
                        ""
                    } else {
                        "<option value=\"\">선택하세요</option>"
                    }
                );
                for opt in options {
                    let esc_opt = escape_html(&opt);
                    let _ = write!(
                        fields_html,
                        "<option value=\"{esc_opt}\">{esc_opt}</option>"
                    );
                }
                fields_html.push_str("</select>");
            } else {
                let input_type = match ptype {
                    "number" => "number",
                    "checkbox" => "checkbox",
                    "date" => "date",
                    _ => "text",
                };
                let extra = if input_type == "checkbox" {
                    " value=\"1\""
                } else if input_type == "number" {
                    " maxlength=\"5000\" step=\"any\""
                } else {
                    " maxlength=\"5000\""
                };
                let _ = write!(
                    fields_html,
                    "<input type=\"{input_type}\" name=\"values[{}]\"{extra}>",
                    escape_html(key)
                );
            }
            fields_html.push_str("</label>");
        }
    }

    let fav = escape_html(&asset_url(&state.config.public_assets_dir, "moa-favicon.svg"));
    let app_css = escape_html(&asset_url(&state.config.public_assets_dir, "app.css"));
    let html = format!(
        "<!doctype html><html lang=\"ko\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width, initial-scale=1\"><meta name=\"robots\" content=\"noindex, nofollow\"><title>{title}</title><link rel=\"icon\" type=\"image/svg+xml\" href=\"{fav}\"><link rel=\"stylesheet\" href=\"{app_css}\"></head><body><main class=\"main\"><h1>{title}</h1><form method=\"post\" action=\"{action}\"><input type=\"hidden\" name=\"signature\" value=\"{sig}\">{fields_html}<button class=\"btn\" type=\"submit\">제출하기</button></form><p class=\"muted\">조건에 맞지 않는 답은 제출할 때 제외됩니다. 모아 공개 폼</p></main></body></html>",
        title = escape_html(view_name),
        action = escape_html(&action_url),
        sig = escape_html(&sig),
    );

    public_html_response(StatusCode::OK, html, false)
}

/// Submits a public form response (`POST /community/pub/{pubtoken}/form/{viewid}/submit`).
pub async fn pub_form_submit(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath((pubtoken, view_id)): AxumPath<(String, String)>,
    body_bytes: Bytes,
) -> Response {
    if body_bytes.len() > MAX_PUBLIC_FORM_BYTES {
        return apply_public_headers(
            json_err(StatusCode::PAYLOAD_TOO_LARGE, "내용이 너무 큽니다"),
            true,
        );
    }
    if !community_schema_ready(&state).await {
        return public_missing();
    }
    let pool = state.db.pool();
    let Some(pub_row) = resolve_publication(pool, &pubtoken).await.ok().flatten() else {
        return public_missing();
    };
    let Some((db_row, view)) = resolve_public_form(pool, pub_row.page_id, &view_id)
        .await
        .ok()
        .flatten()
    else {
        return public_missing();
    };

    let client_ip = ctx.client_ip.as_deref().unwrap_or("");
    let rate_key = format!("submit:{client_ip}");
    if !matches!(
        check_public_rate(pool, &state.config.app_secret, &rate_key, 60, 5).await,
        Ok(true)
    ) {
        return public_rate_limited();
    }

    let content_type = headers
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let is_json = content_type.contains("application/json");
    if content_type.contains("multipart/form-data") {
        return apply_public_headers(bad_req(MSG_BAD_REQUEST), true);
    }

    let (sig_str, mut values) = if is_json {
        let Ok(Value::Object(obj)) = serde_json::from_slice::<Value>(&body_bytes) else {
            return apply_public_headers(bad_req(MSG_BAD_REQUEST), true);
        };
        if !check_allowed_keys(&obj, &["signature", "values"]) {
            return apply_public_headers(bad_req(MSG_BAD_REQUEST), true);
        }
        let Some(vals) = obj.get("values").and_then(Value::as_object) else {
            return apply_public_headers(bad_req(MSG_BAD_REQUEST), true);
        };
        let Some(sig) = obj.get("signature").and_then(Value::as_str) else {
            return apply_public_headers(json_err(StatusCode::FORBIDDEN, MSG_FORBIDDEN), true);
        };
        (sig.to_string(), vals.clone())
    } else {
        let Ok((sig_opt, vals)) = parse_urlencoded_form(&body_bytes) else {
            return apply_public_headers(bad_req(MSG_BAD_REQUEST), true);
        };
        let Some(sig) = sig_opt else {
            return apply_public_headers(json_err(StatusCode::FORBIDDEN, MSG_FORBIDDEN), true);
        };
        (sig, vals)
    };

    let initial_schema = schema_list(&db_row.schema);
    let value_keys: Vec<String> = values.keys().cloned().collect();
    for key in value_keys {
        let ptype = if key == "title" {
            "text"
        } else {
            let Some(p) = find_schema_prop(&initial_schema, &key) else {
                return apply_public_headers(bad_req(MSG_BAD_REQUEST), true);
            };
            p.get("type").and_then(Value::as_str).unwrap_or("")
        };
        if !matches!(
            ptype,
            "text" | "number" | "checkbox" | "date" | "select" | "multi_select"
        ) {
            return apply_public_headers(bad_req(MSG_BAD_REQUEST), true);
        }
        if !is_json {
            if let Some(s) = values.get(&key).and_then(Value::as_str).map(str::to_string) {
                let coerced = match ptype {
                    "number" => {
                        if s.is_empty() {
                            Value::Null
                        } else if let Ok(i) = s.parse::<i64>() {
                            json!(i)
                        } else if let Ok(f) = s.parse::<f64>() {
                            json!(f)
                        } else {
                            Value::String(s)
                        }
                    }
                    "checkbox" => Value::Bool(s == "1"),
                    "date" => {
                        if s.is_empty() {
                            Value::Null
                        } else {
                            json!({ "start": s })
                        }
                    }
                    _ => {
                        if s.is_empty() {
                            Value::Null
                        } else {
                            Value::String(s)
                        }
                    }
                };
                values.insert(key, coerced);
            }
        }
    }

    let _ = view; // Re-read inside locked transaction below.

    let mut tx = match pool.begin().await {
        Ok(t) => t,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    if sqlx::query("SELECT id FROM community.web_publications WHERE id = $1 FOR UPDATE")
        .bind(pub_row.id)
        .fetch_optional(&mut *tx)
        .await
        .is_err()
    {
        let _ = tx.rollback().await;
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    let Some(fresh_pub) = resolve_publication_tx(&mut tx, &pubtoken)
        .await
        .ok()
        .flatten()
    else {
        let _ = tx.rollback().await;
        return public_missing();
    };
    let Some((fresh_db, _)) = resolve_public_form_tx(&mut tx, fresh_pub.page_id, &view_id)
        .await
        .ok()
        .flatten()
    else {
        let _ = tx.rollback().await;
        return public_missing();
    };

    if !verify_public_form_sig_syntax(
        fresh_pub.id,
        &view_id,
        &sig_str,
        &state.config.app_secret,
    ) {
        let _ = tx.rollback().await;
        return apply_public_headers(json_err(StatusCode::FORBIDDEN, MSG_FORBIDDEN), true);
    }

    let sig_hash = sha256_hex(sig_str.as_bytes());
    let used = sqlx::query(
        "INSERT INTO community.public_form_uses (nonce_hash, publication_id) \
         VALUES ($1, $2) ON CONFLICT DO NOTHING",
    )
    .bind(&sig_hash)
    .bind(fresh_pub.id)
    .execute(&mut *tx)
    .await;
    match used {
        Ok(r) if r.rows_affected() == 1 => {}
        Ok(_) => {
            let _ = tx.rollback().await;
            return apply_public_headers(json_err(StatusCode::FORBIDDEN, MSG_FORBIDDEN), true);
        }
        Err(_) => {
            let _ = tx.rollback().await;
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
        }
    }

    if sqlx::query("SELECT id FROM community.databases WHERE id = $1 FOR UPDATE")
        .bind(fresh_db.id)
        .fetch_optional(&mut *tx)
        .await
        .is_err()
    {
        let _ = tx.rollback().await;
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    let Some((locked_db, locked_view)) =
        resolve_public_form_tx(&mut tx, fresh_pub.page_id, &view_id)
            .await
            .ok()
            .flatten()
    else {
        let _ = tx.rollback().await;
        return public_missing();
    };

    let locked_schema = schema_list(&locked_db.schema);
    let Ok((clean_title, clean_props)) =
        validate_public_form_values(&locked_view, &locked_schema, &values)
    else {
        let _ = tx.rollback().await;
        return apply_public_headers(bad_req(MSG_BAD_REQUEST), true);
    };

    let daily_count: i64 = match sqlx::query_scalar(
        "SELECT count(*)::bigint \
           FROM community.pages \
          WHERE database_id = $1 \
            AND form_view_id = $2 \
            AND created_at >= date_trunc('day', now() AT TIME ZONE 'Asia/Seoul') AT TIME ZONE 'Asia/Seoul'",
    )
    .bind(locked_db.id)
    .bind(&view_id)
    .fetch_one(&mut *tx)
    .await
    {
        Ok(c) => c,
        Err(_) => {
            let _ = tx.rollback().await;
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
        }
    };
    if daily_count >= 1000 {
        let _ = tx.rollback().await;
        return public_rate_limited();
    }

    let row_count: i64 = match sqlx::query_scalar(
        "SELECT count(*)::bigint FROM community.pages WHERE database_id = $1 AND deleted_at IS NULL",
    )
    .bind(locked_db.id)
    .fetch_one(&mut *tx)
    .await
    {
        Ok(c) => c,
        Err(_) => {
            let _ = tx.rollback().await;
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
        }
    };
    if row_count >= MAX_DB_ROWS {
        let _ = tx.rollback().await;
        return apply_public_headers(bad_req(MSG_BAD_REQUEST), true);
    }

    let db_page = match sqlx::query_as::<_, DbPageTargetRow>(
        "SELECT p.id, p.space_id, p.author_id, s.kind AS space_kind, s.owner_user_id AS space_owner_user_id \
           FROM community.pages p \
           JOIN community.spaces s ON s.id = p.space_id \
          WHERE p.id = $1",
    )
    .bind(locked_db.page_id)
    .fetch_optional(&mut *tx)
    .await
    {
        Ok(Some(r)) => r,
        _ => {
            let _ = tx.rollback().await;
            return public_missing();
        }
    };

    let position = match community_next_position(&mut *tx, db_page.space_id, Some(db_page.id)).await
    {
        Ok(p) => p,
        Err(_) => {
            let _ = tx.rollback().await;
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
        }
    };

    let empty_doc = json!({
        "schema": 1,
        "blocks": [{ "id": Uuid::new_v4().to_string(), "type": "paragraph", "text": [] }]
    });
    let extracted = extract_doc(&empty_doc);
    let idx_text = format!("{clean_title} {}", extracted.plain_text);
    let (tsv, _) = index_text(&[&idx_text]);
    let anonymous = locked_view
        .get("anonymous")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let notify = locked_view
        .get("notify")
        .and_then(Value::as_bool)
        .unwrap_or(true);

    let new_page_id: i64 = match sqlx::query_scalar(
        "INSERT INTO community.pages \
             (public_id, space_id, parent_page_id, title, doc, doc_version, plain_text, search_tsv, block_count, \
              author_id, last_edited_by, visibility, position, database_id, properties, \
              form_view_id, form_anonymous, public_form_response) \
         VALUES ($1, $2, $3, $4, $5, 1, $6, strip(to_tsvector('simple', $7)), $8, \
                 NULL, NULL, 'private', $9, $10, $11, $12, $13, true) \
         RETURNING id",
    )
    .bind(Uuid::new_v4())
    .bind(db_page.space_id)
    .bind(db_page.id)
    .bind(&clean_title)
    .bind(&empty_doc)
    .bind(&extracted.plain_text)
    .bind(&tsv)
    .bind(extracted.block_count as i32)
    .bind(position)
    .bind(locked_db.id)
    .bind(Value::Object(clean_props))
    .bind(&view_id)
    .bind(anonymous)
    .fetch_one(&mut *tx)
    .await
    {
        Ok(id) => id,
        Err(_) => {
            let _ = tx.rollback().await;
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
        }
    };

    if community_rewrite_derived(
        &mut tx,
        new_page_id,
        &extracted.block_rows,
        &extracted.link_refs,
    )
    .await
    .is_err()
    {
        let _ = tx.rollback().await;
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    if tx.commit().await.is_err() {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    if notify {
        let recipient = if db_page.space_kind == "personal" {
            db_page.space_owner_user_id
        } else {
            db_page.author_id
        };
        if let Some(uid) = recipient {
            let _ = community_notify(
                pool,
                uid,
                "form_response",
                None,
                Some(new_page_id),
                None,
                None,
                None,
            )
            .await;
        }
    }

    audit_community(
        &state,
        &ctx,
        None,
        "pub.submit",
        Some("system"),
        Some(fresh_pub.id),
        None,
        "allow",
        None,
        None,
        "웹 공개 폼 응답 제출",
    )
    .await;

    if is_json {
        apply_public_headers(
            (StatusCode::CREATED, Json(json!({ "ok": true }))).into_response(),
            true,
        )
    } else {
        public_html_response(
            StatusCode::OK,
            "<!doctype html><html lang=\"ko\"><meta charset=\"utf-8\"><title>제출 완료</title><p>답변을 제출했습니다.</p></html>".to_string(),
            false,
        )
    }
}

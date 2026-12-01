use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use axum::body::Bytes;
use axum::extract::{Extension, Path as AxumPath, State};
use axum::http::header::{
    AUTHORIZATION, CACHE_CONTROL, CONTENT_TYPE, COOKIE, LOCATION, PRAGMA, WWW_AUTHENTICATE,
};
use axum::http::{HeaderMap, HeaderValue, StatusCode, Uri};
use axum::response::{Html, IntoResponse, Json, Response};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use chrono::{DateTime, Utc};
use moa_core::authz::{
    can_community_write, is_valid_role, next_forced_step, ROLE_GUEST,
};
use moa_core::security::{
    constant_time_eq, csrf_token, sha256_hex, LEGACY_COOKIE_NAME, SESSION_COOKIE_NAME,
};
use moa_core::{AppConfig, RequestContext};
use moa_db::audit::AuditInput;
use moa_db::auth::SessionUser;
use moa_db::models::UserRow;
use moa_web::assets::asset_url;
use moa_web::html::{escape_html, render_wordmark, DesignPrefs};
use rand::rngs::OsRng;
use rand::RngCore;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::{Executor, Postgres};
use uuid::Uuid;

use crate::McpState;

pub const MCP_SCOPES: [&str; 7] = [
    "memories.read",
    "photos.read",
    "memories.write",
    "travel.read",
    "travel.write",
    "work.read",
    "work.write",
];

pub const ACCESS_SECONDS: i64 = 600;

#[derive(Clone, Debug)]
pub struct McpSettings {
    pub app_url: String,
    pub remote_enabled: bool,
    pub redirect_uris_raw: String,
    pub loopback_enabled: bool,
}

impl McpSettings {
    pub fn from_config(config: &AppConfig) -> Self {
        let env_map = load_mcp_env_fallback(config);
        let read_var = |key: &str| -> String {
            if let Ok(v) = std::env::var(key) {
                if !v.is_empty() {
                    return v;
                }
            }
            env_map.get(key).cloned().unwrap_or_default()
        };
        Self {
            app_url: config.app_url.clone(),
            remote_enabled: read_var("MCP_REMOTE_ENABLED") == "1",
            redirect_uris_raw: read_var("MCP_OAUTH_REDIRECT_URIS"),
            loopback_enabled: read_var("MCP_OAUTH_LOOPBACK_ENABLED") == "1",
        }
    }
}

fn load_mcp_env_fallback(config: &AppConfig) -> HashMap<String, String> {
    let mut candidates = Vec::new();
    if let Ok(path) = std::env::var("MOA_ENV_FILE") {
        if !path.is_empty() {
            candidates.push(PathBuf::from(path));
        }
    }
    candidates.push(PathBuf::from(".env"));
    candidates.push(config.repo_root.join(".env"));

    for path in candidates {
        if let Ok(raw) = std::fs::read_to_string(&path) {
            return parse_env_subset(&raw);
        }
    }
    HashMap::new()
}

fn parse_env_subset(raw: &str) -> HashMap<String, String> {
    let mut out = HashMap::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let Some((k, v)) = trimmed.split_once('=') else {
            continue;
        };
        let key = k.trim();
        if !matches!(
            key,
            "MCP_REMOTE_ENABLED" | "MCP_OAUTH_REDIRECT_URIS" | "MCP_OAUTH_LOOPBACK_ENABLED"
        ) {
            continue;
        }
        let mut val = v.trim();
        if val.len() >= 2 {
            let b = val.as_bytes();
            if (b[0] == b'"' && b[b.len() - 1] == b'"')
                || (b[0] == b'\'' && b[b.len() - 1] == b'\'')
            {
                val = &val[1..val.len() - 1];
            }
        }
        out.insert(key.to_string(), val.to_string());
    }
    out
}

#[derive(Clone, Debug)]
pub struct McpAuthContext {
    pub user: UserRow,
    pub scopes: Vec<String>,
    pub grant_id: Uuid,
}

#[derive(Debug, sqlx::FromRow)]
struct McpUserQueryRow {
    pub id: i64,
    pub username: String,
    pub password_hash: String,
    pub role: String,
    pub team_id: Option<i64>,
    pub is_active: bool,
    pub failed_count: i32,
    pub locked_until: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub expires_at: Option<DateTime<Utc>>,
    pub mfa_secret: Option<String>,
    pub mfa_enabled: bool,
    pub mfa_last_step: Option<i64>,
    pub updated_at: DateTime<Utc>,
    pub must_change_password: bool,
    pub mfa_setup_required: bool,
    pub mfa_recovery_required: bool,
    pub password_changed_at: Option<DateTime<Utc>>,
    pub temp_password_issued_at: Option<DateTime<Utc>>,
    pub display_name: Option<String>,
    pub high_contrast: bool,
    pub invited_account: bool,
    pub mcp_security_epoch: i64,
    pub is_expired: bool,
    pub is_locked: bool,
}

impl McpUserQueryRow {
    fn into_user_row(self) -> UserRow {
        UserRow {
            id: self.id,
            username: self.username,
            password_hash: self.password_hash,
            role: self.role,
            team_id: self.team_id,
            is_active: self.is_active,
            failed_count: self.failed_count,
            locked_until: self.locked_until,
            created_at: self.created_at,
            expires_at: self.expires_at,
            mfa_secret: self.mfa_secret,
            mfa_enabled: self.mfa_enabled,
            mfa_last_step: self.mfa_last_step,
            updated_at: self.updated_at,
            must_change_password: self.must_change_password,
            mfa_setup_required: self.mfa_setup_required,
            mfa_recovery_required: self.mfa_recovery_required,
            password_changed_at: self.password_changed_at,
            temp_password_issued_at: self.temp_password_issued_at,
            display_name: self.display_name,
            high_contrast: self.high_contrast,
            invited_account: self.invited_account,
        }
    }
}

#[derive(Debug, sqlx::FromRow)]
struct McpClientRow {
    id: String,
    #[allow(dead_code)]
    name: String,
    redirect_uris: Value,
    grant_types: Value,
}

#[derive(Debug, sqlx::FromRow)]
struct PendingRow {
    client_id: String,
    request: Value,
    expires_at: DateTime<Utc>,
    client_name: String,
    redirect_uris: Value,
}

#[derive(Debug, sqlx::FromRow)]
struct GrantSummaryRow {
    id: Uuid,
    client_name: String,
    scope: String,
    created_at: DateTime<Utc>,
    expires_at: DateTime<Utc>,
    last_used_at: Option<DateTime<Utc>>,
}

#[derive(Debug, sqlx::FromRow)]
struct CodeLookupRow {
    grant_id: Uuid,
    redirect_uri: String,
    challenge: String,
    used_at: Option<DateTime<Utc>>,
    user_id: i64,
    client_id: String,
    security_epoch: i64,
    scope: String,
    resource: String,
    revoked_at: Option<DateTime<Utc>>,
    is_expired: bool,
}

#[derive(Debug, sqlx::FromRow)]
struct RefreshGrantRow {
    grant_id: Uuid,
    user_id: i64,
    client_id: String,
    security_epoch: i64,
    scope: String,
    resource: String,
    revoked_at: Option<DateTime<Utc>>,
    is_expired: bool,
}

#[derive(Debug, sqlx::FromRow)]
struct RefreshTokenStateRow {
    used_at: Option<DateTime<Utc>>,
    is_expired: bool,
}

#[derive(Debug, sqlx::FromRow)]
struct AccessGrantRow {
    grant_id: Uuid,
    user_id: i64,
    security_epoch: i64,
    scope: String,
    resource: String,
    revoked_at: Option<DateTime<Utc>>,
    is_expired: bool,
}

pub fn https_url(uri: &str) -> bool {
    if uri.is_empty()
        || uri.len() > 2048
        || uri
            .bytes()
            .any(|b| b <= 0x20 || b == 0x7f || b == b'\\' || b == b'#')
    {
        return false;
    }
    let Some(rest) = uri.strip_prefix("https://") else {
        return false;
    };
    let authority = rest.split(['/', '?']).next().unwrap_or("");
    if authority.is_empty() || authority.contains('@') {
        return false;
    }
    let host_part = if let Some(after_open) = authority.strip_prefix('[') {
        let Some((ipv6, tail)) = after_open.split_once(']') else {
            return false;
        };
        if ipv6.is_empty() {
            return false;
        }
        if !tail.is_empty() {
            let Some(port_str) = tail.strip_prefix(':') else {
                return false;
            };
            if !is_valid_port(port_str) {
                return false;
            }
        }
        ipv6
    } else if let Some((h, port_str)) = authority.rsplit_once(':') {
        if !is_valid_port(port_str) {
            return false;
        }
        h
    } else {
        authority
    };
    if host_part.is_empty()
        || host_part
            .bytes()
            .any(|b| !(b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b':')))
    {
        return false;
    }
    true
}

fn is_valid_port(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 5
        && !s.starts_with('0')
        && s.bytes().all(|b| b.is_ascii_digit())
        && s.parse::<u16>().is_ok()
}

pub fn issuer(settings: &McpSettings) -> String {
    let trimmed = settings.app_url.trim_end_matches('/');
    if !https_url(trimmed) {
        return String::new();
    }
    let after = trimmed.strip_prefix("https://").unwrap_or("");
    if after.contains('/') || after.contains('?') {
        return String::new();
    }
    trimmed.to_string()
}

pub fn resource(settings: &McpSettings) -> String {
    let iss = issuer(settings);
    if iss.is_empty() {
        String::new()
    } else {
        format!("{iss}/mcp")
    }
}

pub fn redirect_allowlist(settings: &McpSettings) -> Vec<String> {
    let Ok(list) = serde_json::from_str::<Vec<String>>(&settings.redirect_uris_raw) else {
        return Vec::new();
    };
    if list.is_empty() || list.len() > 20 {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(list.len());
    let mut seen = HashSet::with_capacity(list.len());
    for uri in list {
        if !https_url(&uri) {
            return Vec::new();
        }
        if let Some((_, query)) = uri.split_once('?') {
            for pair in query.split('&') {
                let raw_key = pair.split('=').next().unwrap_or("");
                let Some(decoded_key) = url_decode_lossless(raw_key, true) else {
                    return Vec::new();
                };
                if matches!(decoded_key.as_str(), "code" | "state" | "error" | "iss") {
                    return Vec::new();
                }
            }
        }
        if seen.insert(uri.clone()) {
            out.push(uri);
        }
    }
    out
}

pub fn loopback_redirect(uri: &str) -> bool {
    let Some(rest) = uri.strip_prefix("http://127.0.0.1") else {
        return false;
    };
    if rest == "/callback" {
        return true;
    }
    let Some(after_colon) = rest.strip_prefix(':') else {
        return false;
    };
    let Some((port_str, tail)) = after_colon.split_once('/') else {
        return false;
    };
    tail == "callback" && is_valid_port(port_str)
}

pub fn redirect_allowed(settings: &McpSettings, uri: &str) -> bool {
    redirect_allowlist(settings).iter().any(|u| u == uri)
        || (settings.loopback_enabled && loopback_redirect(uri))
}

pub async fn mcp_status(db: &moa_db::Database, settings: &McpSettings) -> &'static str {
    if !settings.remote_enabled {
        return "disabled";
    }
    if issuer(settings).is_empty() || redirect_allowlist(settings).is_empty() {
        return "unconfigured";
    }
    let ready: bool = sqlx::query_scalar(
        "SELECT to_regclass('public.mcp_clients') IS NOT NULL
            AND to_regclass('public.mcp_pending') IS NOT NULL
            AND to_regclass('public.mcp_grants') IS NOT NULL
            AND to_regclass('public.mcp_codes') IS NOT NULL
            AND to_regclass('public.mcp_tokens') IS NOT NULL
            AND EXISTS(SELECT 1 FROM information_schema.columns
                       WHERE table_schema = 'public'
                         AND table_name = 'users'
                         AND column_name = 'mcp_security_epoch')",
    )
    .fetch_one(db.pool())
    .await
    .unwrap_or(false);
    if ready {
        "ready"
    } else {
        "unconfigured"
    }
}

pub fn metadata_json(settings: &McpSettings, authorization: bool) -> Value {
    let iss = issuer(settings);
    if !authorization {
        json!({
            "resource": resource(settings),
            "authorization_servers": [iss],
            "scopes_supported": MCP_SCOPES,
            "bearer_methods_supported": ["header"],
            "resource_name": "모아 내 글·사진·여행",
        })
    } else {
        json!({
            "issuer": iss,
            "authorization_response_iss_parameter_supported": true,
            "authorization_endpoint": format!("{iss}/tbox/oauth/authorize"),
            "token_endpoint": format!("{iss}/tbox/oauth/token"),
            "registration_endpoint": format!("{iss}/tbox/oauth/register"),
            "revocation_endpoint": format!("{iss}/tbox/oauth/revoke"),
            "response_types_supported": ["code"],
            "grant_types_supported": ["authorization_code", "refresh_token"],
            "token_endpoint_auth_methods_supported": ["none"],
            "revocation_endpoint_auth_methods_supported": ["none"],
            "code_challenge_methods_supported": ["S256"],
            "scopes_supported": MCP_SCOPES,
        })
    }
}

pub fn is_handle(s: &str) -> bool {
    s.len() == 43
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

pub fn is_client_id(s: &str) -> bool {
    s.strip_prefix("mcp_client_").is_some_and(is_handle)
}

pub fn is_access_token(s: &str) -> bool {
    s.strip_prefix("mcp_at_").is_some_and(is_handle)
}

pub fn is_refresh_token(s: &str) -> bool {
    s.strip_prefix("mcp_rt_").is_some_and(is_handle)
}

pub fn random_handle() -> String {
    let mut bytes = [0u8; 32];
    OsRng.fill_bytes(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}

pub fn digest_hex(value: &str) -> String {
    sha256_hex(value.as_bytes())
}

pub fn pkce_matches(verifier: &str, challenge: &str) -> bool {
    if !(43..=128).contains(&verifier.len())
        || !verifier
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'~' | b'-'))
    {
        return false;
    }
    if !is_handle(challenge) {
        return false;
    }
    let expected = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    constant_time_eq(challenge, &expected)
}

pub fn parse_scopes(raw: &str) -> Option<Vec<&'static str>> {
    if raw.is_empty() || raw.len() > 200 || raw.trim() != raw {
        return None;
    }
    let parts: Vec<&str> = raw.split(' ').collect();
    let mut seen = HashSet::with_capacity(parts.len());
    for &p in &parts {
        if !MCP_SCOPES.contains(&p) || !seen.insert(p) {
            return None;
        }
    }
    if !seen.contains("memories.read")
        || (seen.contains("work.write") && !seen.contains("work.read"))
        || (seen.contains("travel.write") && !seen.contains("travel.read"))
    {
        return None;
    }
    Some(
        MCP_SCOPES
            .iter()
            .copied()
            .filter(|s| seen.contains(s))
            .collect(),
    )
}

pub fn registration_grants(value: &Value) -> Option<Vec<&'static str>> {
    let arr = value.as_array()?;
    if arr.is_empty() || arr.len() > 2 {
        return None;
    }
    let mut seen = HashSet::with_capacity(arr.len());
    for item in arr {
        let g = item.as_str()?;
        if !matches!(g, "authorization_code" | "refresh_token") || !seen.insert(g) {
            return None;
        }
    }
    if !seen.contains("authorization_code") {
        return None;
    }
    Some(
        ["authorization_code", "refresh_token"]
            .into_iter()
            .filter(|g| seen.contains(g))
            .collect(),
    )
}

fn url_decode_lossless(raw: &str, plus_as_space: bool) -> Option<String> {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' if plus_as_space => {
                out.push(b' ');
                i += 1;
            }
            b'%' => {
                if i + 2 >= bytes.len() {
                    return None;
                }
                let hi = hex_nibble(bytes[i + 1])?;
                let lo = hex_nibble(bytes[i + 2])?;
                out.push((hi << 4) | lo);
                i += 3;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8(out).ok()
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Strict bounded `application/x-www-form-urlencoded` parser matching `McpOAuth::parseForm()`.
pub fn parse_form(raw: &str) -> Option<HashMap<String, String>> {
    if raw.is_empty() || raw.len() > 16384 {
        return None;
    }
    let mut out = HashMap::new();
    for pair in raw.split('&') {
        let (raw_k, raw_v) = pair.split_once('=')?;
        let key = url_decode_lossless(raw_k, true)?;
        let val = url_decode_lossless(raw_v, true)?;
        if key.is_empty()
            || !key.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
            || out.contains_key(&key)
            || val.bytes().any(|b| b <= 0x1f || b == 0x7f)
        {
            return None;
        }
        out.insert(key, val);
    }
    Some(out)
}

fn encode_rfc3986_component(input: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(input.len());
    for &b in input.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push('%');
            out.push(HEX[(b >> 4) as usize] as char);
            out.push(HEX[(b & 0x0f) as usize] as char);
        }
    }
    out
}

pub fn build_redirect_url(base_uri: &str, params: &[(&str, &str)]) -> String {
    let sep = if base_uri.contains('?') { '&' } else { '?' };
    let mut qs = String::new();
    for (idx, (k, v)) in params.iter().enumerate() {
        if idx > 0 {
            qs.push('&');
        }
        qs.push_str(&encode_rfc3986_component(k));
        qs.push('=');
        qs.push_str(&encode_rfc3986_component(v));
    }
    format!("{base_uri}{sep}{qs}")
}

fn no_store_json(status: StatusCode, body: Value) -> Response {
    let mut res = (status, Json(body)).into_response();
    let h = res.headers_mut();
    h.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert(PRAGMA, HeaderValue::from_static("no-cache"));
    res
}

pub fn oauth_fail(error: &str, status: StatusCode) -> Response {
    no_store_json(status, json!({ "error": error }))
}

fn req_ctx(ext: Option<Extension<RequestContext>>) -> RequestContext {
    ext.map(|Extension(c)| c).unwrap_or_else(|| RequestContext {
        request_id: Uuid::new_v4(),
        client_ip: None,
        user_agent: None,
    })
}

pub async fn audit_mcp(
    state: &McpState,
    ctx: &RequestContext,
    actor: Option<&UserRow>,
    action: &str,
    result: &str,
    reason: Option<&str>,
    detail: Option<&Value>,
    summary: &str,
) {
    let _ = state
        .db
        .insert_audit_log(
            &AuditInput {
                request_id: ctx.request_id,
                actor_id: actor.map(|u| u.id),
                actor_name: actor.map(|u| u.username.as_str()),
                actor_role: actor.map(|u| u.role.as_str()),
                action,
                target_type: Some("system"),
                target_id: None,
                target_name: Some("remote_mcp"),
                access_level: None,
                result,
                reason,
                ip: ctx.client_ip.as_deref(),
                user_agent: ctx.user_agent.as_deref(),
                detail,
                summary,
            },
            &state.config.audit_log_file,
        )
        .await;
}

async fn oauth_fail_audited(
    state: &McpState,
    ctx: &RequestContext,
    error: &str,
    status: StatusCode,
) -> Response {
    audit_mcp(
        state,
        ctx,
        None,
        "mcp.oauth",
        "deny",
        Some("rejected"),
        None,
        "원격 MCP OAuth 요청 거부",
    )
    .await;
    oauth_fail(error, status)
}

pub fn check_origin(headers: &HeaderMap, settings: &McpSettings) -> Result<(), Response> {
    let Some(origin_hv) = headers.get("origin") else {
        return Ok(());
    };
    let Ok(origin) = origin_hv.to_str() else {
        return Err(oauth_fail("invalid_request", StatusCode::FORBIDDEN));
    };
    let iss = issuer(settings);
    if iss.is_empty() || origin != iss {
        return Err(oauth_fail("invalid_request", StatusCode::FORBIDDEN));
    }
    Ok(())
}

async fn require_ready(
    state: &McpState,
    settings: &McpSettings,
) -> Result<(), Response> {
    if mcp_status(&state.db, settings).await != "ready" {
        return Err(oauth_fail(
            "temporarily_unavailable",
            StatusCode::SERVICE_UNAVAILABLE,
        ));
    }
    Ok(())
}

pub fn available_scopes(user: &UserRow) -> Vec<&'static str> {
    let role = user.role.as_str();
    let mut out = Vec::new();
    let allow = |policy: &str| -> bool {
        match policy {
            "community.read" => is_valid_role(role),
            "community.write" => can_community_write(role),
            "travel.read" | "travel.write" => role != ROLE_GUEST && is_valid_role(role),
            _ => false,
        }
    };
    for (scope, policy) in [
        ("memories.read", "community.read"),
        ("photos.read", "community.read"),
        ("memories.write", "community.write"),
        ("travel.read", "travel.read"),
        ("travel.write", "travel.write"),
        ("work.read", "community.read"),
        ("work.write", "community.write"),
    ] {
        if allow(policy) {
            out.push(scope);
        }
    }
    out
}

async fn load_mcp_user<'e, E>(ex: E, user_id: i64) -> Result<Option<(UserRow, i64)>, sqlx::Error>
where
    E: Executor<'e, Database = Postgres>,
{
    let row = sqlx::query_as::<_, McpUserQueryRow>(
        "SELECT id, username, password_hash, role, team_id, is_active, failed_count, \
                locked_until, created_at, expires_at, mfa_secret, mfa_enabled, mfa_last_step, \
                updated_at, must_change_password, mfa_setup_required, mfa_recovery_required, \
                password_changed_at, temp_password_issued_at, display_name, high_contrast, \
                invited_account, mcp_security_epoch, \
                (expires_at IS NOT NULL AND expires_at <= now()) AS is_expired, \
                (locked_until IS NOT NULL AND locked_until > now()) AS is_locked \
         FROM public.users WHERE id = $1",
    )
    .bind(user_id)
    .fetch_optional(ex)
    .await?;

    let Some(r) = row else {
        return Ok(None);
    };
    if !r.is_active
        || r.is_expired
        || r.is_locked
        || r.mfa_recovery_required
        || next_forced_step(
            &r.role,
            r.must_change_password,
            r.mfa_enabled,
            r.mfa_recovery_required,
        )
        .is_some()
    {
        return Ok(None);
    }
    let epoch = r.mcp_security_epoch;
    Ok(Some((r.into_user_row(), epoch)))
}

async fn grant_ok<'e, E>(
    ex: E,
    settings: &McpSettings,
    user_id: i64,
    security_epoch: i64,
    scope_str: &str,
    resource_val: &str,
    revoked_at: Option<DateTime<Utc>>,
    is_expired: bool,
) -> Result<Option<UserRow>, sqlx::Error>
where
    E: Executor<'e, Database = Postgres>,
{
    let Some((user, current_epoch)) = load_mcp_user(ex, user_id).await? else {
        return Ok(None);
    };
    let Some(scopes) = parse_scopes(scope_str) else {
        return Ok(None);
    };
    if revoked_at.is_some()
        || is_expired
        || current_epoch != security_epoch
        || resource_val != resource(settings)
    {
        return Ok(None);
    }
    let avail = available_scopes(&user);
    if scopes.iter().any(|s| !avail.contains(s)) {
        return Ok(None);
    }
    Ok(Some(user))
}

fn valid_redirect_for_uris(
    settings: &McpSettings,
    registered_uris: &Value,
    uri: &str,
) -> bool {
    let Some(arr) = registered_uris.as_array() else {
        return false;
    };
    if !redirect_allowed(settings, uri) {
        return false;
    }
    if arr.iter().any(|v| v.as_str() == Some(uri)) {
        return true;
    }
    if !settings.loopback_enabled || !loopback_redirect(uri) {
        return false;
    }
    arr.iter()
        .any(|v| v.as_str().is_some_and(loopback_redirect))
}

async fn load_client<'e, E>(ex: E, id: &str) -> Result<Option<McpClientRow>, sqlx::Error>
where
    E: Executor<'e, Database = Postgres>,
{
    if !is_client_id(id) {
        return Ok(None);
    }
    sqlx::query_as::<_, McpClientRow>(
        "SELECT id, name, redirect_uris, grant_types \
         FROM public.mcp_clients WHERE id = $1 AND expires_at > now()",
    )
    .bind(id)
    .fetch_optional(ex)
    .await
}

fn parse_cookie(headers: &HeaderMap, name: &str) -> Option<String> {
    let raw = headers.get(COOKIE)?.to_str().ok()?;
    for pair in raw.split(';') {
        let trimmed = pair.trim();
        if let Some((k, v)) = trimmed.split_once('=') {
            if k.trim() == name {
                return Some(v.trim().to_string());
            }
        }
    }
    None
}

async fn resolve_cookie_session(
    state: &McpState,
    headers: &HeaderMap,
    client_ip: Option<&str>,
) -> Option<SessionUser> {
    let cookie_name = if state.config.is_https() {
        SESSION_COOKIE_NAME
    } else {
        LEGACY_COOKIE_NAME
    };
    let token = parse_cookie(headers, cookie_name)?;
    if token.len() != 64 || !token.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return None;
    }
    let hash = sha256_hex(token.as_bytes());
    let touch = !headers
        .get("x-qaredi-background")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.trim() == "1");
    state
        .db
        .lookup_valid_session(&hash, state.config.session_idle_min, client_ip, touch)
        .await
        .ok()
        .flatten()
}

fn safe_mcp_connect_return_path(uri: &Uri) -> String {
    if let Some(q) = uri.query() {
        if let Some(form) = parse_form(q) {
            if form.len() == 1 {
                if let Some(pending) = form.get("pending") {
                    if is_handle(pending) {
                        return format!("/tbox/mcp-connect?pending={pending}");
                    }
                }
            }
        }
    }
    "/tbox/mcp-connect".to_string()
}

async fn require_session(
    state: &McpState,
    settings: &McpSettings,
    ctx: &RequestContext,
    headers: &HeaderMap,
    uri: &Uri,
    is_page: bool,
    require_csrf: bool,
) -> Result<SessionUser, Response> {
    check_origin(headers, settings)?;
    if headers.contains_key(AUTHORIZATION) || headers.contains_key("x-api-token") {
        return Err(oauth_fail("access_denied", StatusCode::FORBIDDEN));
    }
    let sess_opt = resolve_cookie_session(state, headers, ctx.client_ip.as_deref()).await;
    let Some(sess) = sess_opt else {
        if is_page {
            let to = safe_mcp_connect_return_path(uri);
            let dest = format!("/tbox/login?to={}", encode_rfc3986_component(&to));
            let mut res = (StatusCode::FOUND, [(LOCATION, dest)]).into_response();
            res.headers_mut()
                .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
            return Err(res);
        }
        return Err(oauth_fail("login_required", StatusCode::UNAUTHORIZED));
    };
    if sess.acting
        || sess.origin != "login"
        || sess.user.mfa_recovery_required
        || next_forced_step(
            &sess.user.role,
            sess.user.must_change_password,
            sess.user.mfa_enabled,
            sess.user.mfa_recovery_required,
        )
        .is_some()
    {
        return Err(oauth_fail("access_denied", StatusCode::FORBIDDEN));
    }
    if require_csrf {
        let Some(provided) = headers.get("x-csrf-token").and_then(|v| v.to_str().ok()) else {
            return Err(oauth_fail("access_denied", StatusCode::FORBIDDEN));
        };
        let expected = csrf_token(&sess.session_id, &state.config.app_secret);
        if !constant_time_eq(provided.trim(), &expected) {
            return Err(oauth_fail("access_denied", StatusCode::FORBIDDEN));
        }
    }
    Ok(sess)
}

pub fn extract_bearer_access_token(headers: &HeaderMap) -> Option<&str> {
    if headers.contains_key("x-api-token") {
        return None;
    }
    let auth = headers.get(AUTHORIZATION)?.to_str().ok()?;
    if auth.len() < 7 {
        return None;
    }
    let (prefix, rest) = auth.split_at(7);
    if !prefix.eq_ignore_ascii_case("Bearer ") {
        return None;
    }
    if is_access_token(rest) {
        Some(rest)
    } else {
        None
    }
}

pub async fn authenticate_bearer(
    state: &McpState,
    ctx: &RequestContext,
    headers: &HeaderMap,
) -> Result<McpAuthContext, Response> {
    let settings = McpSettings::from_config(&state.config);
    require_ready(state, &settings).await?;
    check_origin(headers, &settings)?;

    let unauthorized = || async {
        audit_mcp(
            state,
            ctx,
            None,
            "mcp.auth",
            "deny",
            Some("invalid_token"),
            None,
            "원격 MCP Bearer 토큰 인증 거부",
        )
        .await;
        let iss = issuer(&settings);
        let www_val = format!(
            "Bearer resource_metadata=\"{iss}/.well-known/oauth-protected-resource/mcp\", error=\"invalid_token\""
        );
        let mut res = oauth_fail("invalid_token", StatusCode::UNAUTHORIZED);
        if let Ok(hv) = HeaderValue::from_str(&www_val) {
            res.headers_mut().insert(WWW_AUTHENTICATE, hv);
        }
        res
    };

    let Some(token) = extract_bearer_access_token(headers) else {
        return Err(unauthorized().await);
    };
    let hash = digest_hex(token);
    let row = sqlx::query_as::<_, AccessGrantRow>(
        "SELECT g.id AS grant_id, g.user_id, g.security_epoch, g.scope, g.resource, g.revoked_at, \
                (g.expires_at <= now() OR t.expires_at <= now() OR c.expires_at <= now()) AS is_expired \
         FROM public.mcp_tokens t \
         JOIN public.mcp_grants g ON g.id = t.grant_id \
         JOIN public.mcp_clients c ON c.id = g.client_id \
         WHERE t.token_hash = $1 AND t.kind = 'access'",
    )
    .bind(&hash)
    .fetch_optional(state.db.pool())
    .await
    .map_err(|_| oauth_fail("server_error", StatusCode::INTERNAL_SERVER_ERROR))?;

    let Some(row) = row else {
        return Err(unauthorized().await);
    };
    let user = grant_ok(
        state.db.pool(),
        &settings,
        row.user_id,
        row.security_epoch,
        &row.scope,
        &row.resource,
        row.revoked_at,
        row.is_expired,
    )
    .await
    .map_err(|_| oauth_fail("server_error", StatusCode::INTERNAL_SERVER_ERROR))?;

    let Some(user) = user else {
        return Err(unauthorized().await);
    };

    let _ = sqlx::query(
        "UPDATE public.mcp_grants SET last_used_at = now() \
         WHERE id = $1 AND (last_used_at IS NULL OR last_used_at < now() - interval '1 minute')",
    )
    .bind(row.grant_id)
    .execute(state.db.pool())
    .await;

    let scopes = row
        .scope
        .split(' ')
        .map(str::to_string)
        .collect::<Vec<_>>();
    Ok(McpAuthContext {
        user,
        scopes,
        grant_id: row.grant_id,
    })
}

pub async fn well_known_protected_resource(State(state): State<McpState>) -> Response {
    let settings = McpSettings::from_config(&state.config);
    if let Err(resp) = require_ready(&state, &settings).await {
        return resp;
    }
    no_store_json(StatusCode::OK, metadata_json(&settings, false))
}

pub async fn well_known_authorization_server(State(state): State<McpState>) -> Response {
    let settings = McpSettings::from_config(&state.config);
    if let Err(resp) = require_ready(&state, &settings).await {
        return resp;
    }
    no_store_json(StatusCode::OK, metadata_json(&settings, true))
}

pub async fn oauth_register(
    State(state): State<McpState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let settings = McpSettings::from_config(&state.config);
    if let Err(resp) = require_ready(&state, &settings).await {
        return resp;
    }
    if let Err(resp) = check_origin(&headers, &settings) {
        return resp;
    }
    if body.len() > 16384 {
        return oauth_fail("invalid_request", StatusCode::BAD_REQUEST);
    }
    let Ok(input) = serde_json::from_slice::<Value>(&body) else {
        return oauth_fail("invalid_request", StatusCode::BAD_REQUEST);
    };
    let Some(obj) = input.as_object() else {
        return oauth_fail("invalid_client_metadata", StatusCode::BAD_REQUEST);
    };

    let Some(uris_arr) = obj.get("redirect_uris").and_then(Value::as_array) else {
        return oauth_fail("invalid_client_metadata", StatusCode::BAD_REQUEST);
    };
    if uris_arr.is_empty() || uris_arr.len() > 10 {
        return oauth_fail("invalid_client_metadata", StatusCode::BAD_REQUEST);
    }
    let mut uris = Vec::with_capacity(uris_arr.len());
    for u in uris_arr {
        let Some(s) = u.as_str() else {
            return oauth_fail("invalid_redirect_uri", StatusCode::BAD_REQUEST);
        };
        uris.push(s.to_string());
    }

    let name = match obj.get("client_name") {
        None => "ChatGPT".to_string(),
        Some(v) => {
            let Some(s) = v.as_str() else {
                return oauth_fail("invalid_client_metadata", StatusCode::BAD_REQUEST);
            };
            let len = s.chars().count();
            if len == 0 || len > 80 || s.chars().any(char::is_control) {
                return oauth_fail("invalid_client_metadata", StatusCode::BAD_REQUEST);
            }
            s.to_string()
        }
    };

    let auth_method_ok = obj
        .get("token_endpoint_auth_method")
        .map_or(true, |v| v.as_str() == Some("none"));
    if !auth_method_ok {
        return oauth_fail("invalid_client_metadata", StatusCode::BAD_REQUEST);
    }

    let default_grants = json!(["authorization_code", "refresh_token"]);
    let Some(grants) = registration_grants(obj.get("grant_types").unwrap_or(&default_grants))
    else {
        return oauth_fail("invalid_client_metadata", StatusCode::BAD_REQUEST);
    };

    let response_types_ok = match obj.get("response_types") {
        None => true,
        Some(v) => v
            .as_array()
            .is_some_and(|a| a.len() == 1 && a[0].as_str() == Some("code")),
    };
    if !response_types_ok {
        return oauth_fail("invalid_client_metadata", StatusCode::BAD_REQUEST);
    }

    for uri in &uris {
        if !redirect_allowed(&settings, uri) {
            return oauth_fail("invalid_redirect_uri", StatusCode::BAD_REQUEST);
        }
    }

    let mut unique_uris = Vec::with_capacity(uris.len());
    let mut seen_uris = HashSet::with_capacity(uris.len());
    for u in uris {
        if seen_uris.insert(u.clone()) {
            unique_uris.push(u);
        }
    }

    let mut tx = match state.db.pool().begin().await {
        Ok(t) => t,
        Err(_) => return oauth_fail("server_error", StatusCode::INTERNAL_SERVER_ERROR),
    };
    if sqlx::query("SELECT pg_advisory_xact_lock(724016, 1)")
        .execute(&mut *tx)
        .await
        .is_err()
    {
        return oauth_fail("server_error", StatusCode::INTERNAL_SERVER_ERROR);
    }
    if cleanup_mcp_tables(&mut tx).await.is_err() {
        return oauth_fail("server_error", StatusCode::INTERNAL_SERVER_ERROR);
    }
    let client_count: i64 = sqlx::query_scalar("SELECT count(*)::bigint FROM public.mcp_clients")
        .fetch_one(&mut *tx)
        .await
        .unwrap_or(2000);
    if client_count >= 2000 {
        let _ = tx.rollback().await;
        return oauth_fail("temporarily_unavailable", StatusCode::SERVICE_UNAVAILABLE);
    }

    let client_id = format!("mcp_client_{}", random_handle());
    let uris_json = json!(unique_uris);
    let grants_json = json!(grants);
    if sqlx::query(
        "INSERT INTO public.mcp_clients(id, name, redirect_uris, grant_types) \
         VALUES ($1, $2, $3, $4)",
    )
    .bind(&client_id)
    .bind(&name)
    .bind(&uris_json)
    .bind(&grants_json)
    .execute(&mut *tx)
    .await
    .is_err()
    {
        return oauth_fail("server_error", StatusCode::INTERNAL_SERVER_ERROR);
    }
    if tx.commit().await.is_err() {
        return oauth_fail("server_error", StatusCode::INTERNAL_SERVER_ERROR);
    }

    no_store_json(
        StatusCode::CREATED,
        json!({
            "client_id": client_id,
            "client_id_issued_at": Utc::now().timestamp(),
            "client_name": name,
            "redirect_uris": unique_uris,
            "token_endpoint_auth_method": "none",
            "grant_types": grants,
            "response_types": ["code"],
        }),
    )
}

async fn cleanup_mcp_tables(tx: &mut sqlx::Transaction<'_, Postgres>) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM public.mcp_pending WHERE expires_at <= now()")
        .execute(&mut **tx)
        .await?;
    sqlx::query("DELETE FROM public.mcp_grants WHERE expires_at <= now()")
        .execute(&mut **tx)
        .await?;
    sqlx::query(
        "DELETE FROM public.mcp_clients c \
         WHERE (c.expires_at <= now() \
                OR (c.authorized_at IS NULL AND c.created_at < now() - interval '10 minutes')) \
           AND NOT EXISTS(SELECT 1 FROM public.mcp_grants g WHERE g.client_id = c.id) \
           AND NOT EXISTS(SELECT 1 FROM public.mcp_pending p WHERE p.client_id = c.id)",
    )
    .execute(&mut **tx)
    .await?;
    Ok(())
}

pub async fn oauth_authorize_get(
    State(state): State<McpState>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    let settings = McpSettings::from_config(&state.config);
    if let Err(resp) = require_ready(&state, &settings).await {
        return resp;
    }
    if let Err(resp) = check_origin(&headers, &settings) {
        return resp;
    }
    let Some(query) = parse_form(uri.query().unwrap_or("")) else {
        return oauth_fail("invalid_request", StatusCode::BAD_REQUEST);
    };

    let client_id = query.get("client_id").map(String::as_str).unwrap_or("");
    let client = match load_client(state.db.pool(), client_id).await {
        Ok(c) => c,
        Err(_) => return oauth_fail("server_error", StatusCode::INTERNAL_SERVER_ERROR),
    };
    let scope_raw = query
        .get("scope")
        .map(String::as_str)
        .unwrap_or("memories.read");
    let scopes = parse_scopes(scope_raw);
    let redirect_uri = query.get("redirect_uri").map(String::as_str).unwrap_or("");
    let response_type = query.get("response_type").map(String::as_str).unwrap_or("");
    let req_resource = query.get("resource").map(String::as_str).unwrap_or("");
    let challenge_method = query
        .get("code_challenge_method")
        .map(String::as_str)
        .unwrap_or("");
    let challenge = query.get("code_challenge").map(String::as_str).unwrap_or("");
    let state_param = query.get("state").map(String::as_str);

    let res_url = resource(&settings);
    let (Some(client), Some(scopes), Some(state_val)) = (client, scopes, state_param) else {
        return oauth_fail("invalid_request", StatusCode::BAD_REQUEST);
    };
    if !valid_redirect_for_uris(&settings, &client.redirect_uris, redirect_uri)
        || response_type != "code"
        || req_resource != res_url
        || challenge_method != "S256"
        || !is_handle(challenge)
        || state_val.is_empty()
        || state_val.len() > 512
    {
        return oauth_fail("invalid_request", StatusCode::BAD_REQUEST);
    }

    let request_json = json!({
        "redirect_uri": redirect_uri,
        "scope": scopes.join(" "),
        "resource": res_url,
        "challenge": challenge,
        "state": state_val,
    });
    let handle = random_handle();
    let handle_hash = digest_hex(&handle);

    let mut tx = match state.db.pool().begin().await {
        Ok(t) => t,
        Err(_) => return oauth_fail("server_error", StatusCode::INTERNAL_SERVER_ERROR),
    };
    if sqlx::query("SELECT pg_advisory_xact_lock(724016, 2)")
        .execute(&mut *tx)
        .await
        .is_err()
    {
        return oauth_fail("server_error", StatusCode::INTERNAL_SERVER_ERROR);
    }
    if sqlx::query("DELETE FROM public.mcp_pending WHERE expires_at <= now()")
        .execute(&mut *tx)
        .await
        .is_err()
    {
        return oauth_fail("server_error", StatusCode::INTERNAL_SERVER_ERROR);
    }
    let pending_count: i64 = sqlx::query_scalar("SELECT count(*)::bigint FROM public.mcp_pending")
        .fetch_one(&mut *tx)
        .await
        .unwrap_or(5000);
    if pending_count >= 5000 {
        let _ = tx.rollback().await;
        return oauth_fail("temporarily_unavailable", StatusCode::SERVICE_UNAVAILABLE);
    }
    if sqlx::query(
        "INSERT INTO public.mcp_pending(handle_hash, client_id, request) VALUES ($1, $2, $3)",
    )
    .bind(&handle_hash)
    .bind(&client.id)
    .bind(&request_json)
    .execute(&mut *tx)
    .await
    .is_err()
    {
        return oauth_fail("server_error", StatusCode::INTERNAL_SERVER_ERROR);
    }
    if tx.commit().await.is_err() {
        return oauth_fail("server_error", StatusCode::INTERNAL_SERVER_ERROR);
    }

    let dest = format!("/tbox/mcp-connect?pending={handle}");
    let mut res = (StatusCode::FOUND, [(LOCATION, dest)]).into_response();
    res.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    res
}

async fn claim_pending(
    tx: &mut sqlx::Transaction<'_, Postgres>,
    handle: &str,
    session_id: &str,
    user_id: i64,
) -> Result<Option<PendingRow>, sqlx::Error> {
    if !is_handle(handle) {
        return Ok(None);
    }
    let hash = digest_hex(handle);
    sqlx::query(
        "UPDATE public.mcp_pending SET session_id = $1, user_id = $2 \
         WHERE handle_hash = $3 AND expires_at > now() AND session_id IS NULL",
    )
    .bind(session_id)
    .bind(user_id)
    .bind(&hash)
    .execute(&mut **tx)
    .await?;

    sqlx::query_as::<_, PendingRow>(
        "SELECT p.client_id, p.request, p.expires_at, c.name AS client_name, c.redirect_uris \
         FROM public.mcp_pending p \
         JOIN public.mcp_clients c ON c.id = p.client_id \
         WHERE p.handle_hash = $1 AND p.session_id = $2 AND p.user_id = $3 \
           AND p.expires_at > now() AND c.expires_at > now() \
         FOR UPDATE OF p",
    )
    .bind(&hash)
    .bind(session_id)
    .bind(user_id)
    .fetch_optional(&mut **tx)
    .await
}

pub async fn oauth_authorize_post(
    State(state): State<McpState>,
    ext: Option<Extension<RequestContext>>,
    headers: HeaderMap,
    uri: Uri,
    body: Bytes,
) -> Response {
    let ctx = req_ctx(ext);
    let settings = McpSettings::from_config(&state.config);
    let sess = match require_session(&state, &settings, &ctx, &headers, &uri, false, true).await {
        Ok(s) => s,
        Err(resp) => return resp,
    };
    if let Err(resp) = require_ready(&state, &settings).await {
        return resp;
    }
    if body.len() > 4096 {
        return oauth_fail("invalid_request", StatusCode::BAD_REQUEST);
    }
    let Ok(input) = serde_json::from_slice::<Value>(&body) else {
        return oauth_fail("invalid_request", StatusCode::BAD_REQUEST);
    };
    let Some(obj) = input.as_object() else {
        return oauth_fail("invalid_request", StatusCode::BAD_REQUEST);
    };
    let Some(handle) = obj.get("pending").and_then(Value::as_str) else {
        return oauth_fail("invalid_request", StatusCode::BAD_REQUEST);
    };
    let Some(approve) = obj.get("approve").and_then(Value::as_bool) else {
        return oauth_fail("invalid_request", StatusCode::BAD_REQUEST);
    };

    let mut tx = match state.db.pool().begin().await {
        Ok(t) => t,
        Err(_) => return oauth_fail("server_error", StatusCode::INTERNAL_SERVER_ERROR),
    };
    let pending = match claim_pending(&mut tx, handle, &sess.session_id, sess.user.id).await {
        Ok(Some(p)) => p,
        Ok(None) => {
            let _ = tx.rollback().await;
            return oauth_fail("invalid_request", StatusCode::BAD_REQUEST);
        }
        Err(_) => return oauth_fail("server_error", StatusCode::INTERNAL_SERVER_ERROR),
    };

    let req_redirect = pending
        .request
        .get("redirect_uri")
        .and_then(Value::as_str)
        .unwrap_or("");
    let req_resource = pending
        .request
        .get("resource")
        .and_then(Value::as_str)
        .unwrap_or("");
    let req_scope = pending
        .request
        .get("scope")
        .and_then(Value::as_str)
        .unwrap_or("");
    let req_challenge = pending
        .request
        .get("challenge")
        .and_then(Value::as_str)
        .unwrap_or("");
    let req_state = pending
        .request
        .get("state")
        .and_then(Value::as_str)
        .unwrap_or("");

    let res_url = resource(&settings);
    if !valid_redirect_for_uris(&settings, &pending.redirect_uris, req_redirect)
        || req_resource != res_url
    {
        let _ = tx.rollback().await;
        return oauth_fail("invalid_request", StatusCode::BAD_REQUEST);
    }

    let scopes_arr = match obj.get("scopes") {
        None => Vec::new(),
        Some(v) => {
            let Some(arr) = v.as_array() else {
                let _ = tx.rollback().await;
                return oauth_fail("invalid_scope", StatusCode::BAD_REQUEST);
            };
            let mut tmp = Vec::with_capacity(arr.len());
            for item in arr {
                let Some(s) = item.as_str() else {
                    let _ = tx.rollback().await;
                    return oauth_fail("invalid_scope", StatusCode::BAD_REQUEST);
                };
                tmp.push(s);
            }
            tmp
        }
    };
    let chosen = parse_scopes(&scopes_arr.join(" "));

    if sqlx::query("SELECT id FROM public.users WHERE id = $1 FOR UPDATE")
        .bind(sess.user.id)
        .execute(&mut *tx)
        .await
        .is_err()
    {
        let _ = tx.rollback().await;
        return oauth_fail("server_error", StatusCode::INTERNAL_SERVER_ERROR);
    }
    let current = match load_mcp_user(&mut *tx, sess.user.id).await {
        Ok(Some(c)) => c,
        Ok(None) => {
            let _ = tx.rollback().await;
            return oauth_fail("access_denied", StatusCode::FORBIDDEN);
        }
        Err(_) => {
            let _ = tx.rollback().await;
            return oauth_fail("server_error", StatusCode::INTERNAL_SERVER_ERROR);
        }
    };
    let (current_user, current_epoch) = current;

    let req_scopes: HashSet<&str> = req_scope.split(' ').collect();
    let avail = available_scopes(&current_user);

    let iss = issuer(&settings);
    let redirect_url = if approve {
        let Some(chosen_scopes) = chosen else {
            let _ = tx.rollback().await;
            return oauth_fail("invalid_scope", StatusCode::BAD_REQUEST);
        };
        if chosen_scopes
            .iter()
            .any(|s| !req_scopes.contains(s) || !avail.contains(s))
        {
            let _ = tx.rollback().await;
            return oauth_fail("invalid_scope", StatusCode::BAD_REQUEST);
        }
        if sqlx::query(
            "UPDATE public.mcp_grants SET revoked_at = now() \
             WHERE user_id = $1 AND revoked_at IS NULL AND security_epoch <> $2",
        )
        .bind(current_user.id)
        .bind(current_epoch)
        .execute(&mut *tx)
        .await
        .is_err()
        {
            let _ = tx.rollback().await;
            return oauth_fail("server_error", StatusCode::INTERNAL_SERVER_ERROR);
        }
        let active_grants: i64 = sqlx::query_scalar(
            "SELECT count(*)::bigint FROM public.mcp_grants \
             WHERE user_id = $1 AND revoked_at IS NULL AND expires_at > now()",
        )
        .bind(current_user.id)
        .fetch_one(&mut *tx)
        .await
        .unwrap_or(100);
        if active_grants >= 100 {
            let _ = tx.rollback().await;
            return oauth_fail("temporarily_unavailable", StatusCode::SERVICE_UNAVAILABLE);
        }

        let grant_id = Uuid::new_v4();
        let code = random_handle();
        let code_hash = digest_hex(&code);
        let chosen_scope_str = chosen_scopes.join(" ");

        if sqlx::query(
            "INSERT INTO public.mcp_grants(id, user_id, client_id, security_epoch, scope, resource, expires_at) \
             SELECT $1, $2, id, $3, $4, $5, LEAST(expires_at, now() + interval '30 days') \
             FROM public.mcp_clients WHERE id = $6",
        )
        .bind(grant_id)
        .bind(current_user.id)
        .bind(current_epoch)
        .bind(&chosen_scope_str)
        .bind(&res_url)
        .bind(&pending.client_id)
        .execute(&mut *tx)
        .await
        .is_err()
        {
            let _ = tx.rollback().await;
            return oauth_fail("server_error", StatusCode::INTERNAL_SERVER_ERROR);
        }

        if sqlx::query(
            "INSERT INTO public.mcp_codes(code_hash, grant_id, redirect_uri, challenge) \
             VALUES ($1, $2, $3, $4)",
        )
        .bind(&code_hash)
        .bind(grant_id)
        .bind(req_redirect)
        .bind(req_challenge)
        .execute(&mut *tx)
        .await
        .is_err()
        {
            let _ = tx.rollback().await;
            return oauth_fail("server_error", StatusCode::INTERNAL_SERVER_ERROR);
        }

        if sqlx::query(
            "UPDATE public.mcp_clients SET authorized_at = COALESCE(authorized_at, now()) WHERE id = $1",
        )
        .bind(&pending.client_id)
        .execute(&mut *tx)
        .await
        .is_err()
        {
            let _ = tx.rollback().await;
            return oauth_fail("server_error", StatusCode::INTERNAL_SERVER_ERROR);
        }

        build_redirect_url(
            req_redirect,
            &[("state", req_state), ("iss", &iss), ("code", &code)],
        )
    } else {
        build_redirect_url(
            req_redirect,
            &[
                ("state", req_state),
                ("iss", &iss),
                ("error", "access_denied"),
            ],
        )
    };

    if sqlx::query("DELETE FROM public.mcp_pending WHERE handle_hash = $1")
        .bind(digest_hex(handle))
        .execute(&mut *tx)
        .await
        .is_err()
    {
        let _ = tx.rollback().await;
        return oauth_fail("server_error", StatusCode::INTERNAL_SERVER_ERROR);
    }

    if tx.commit().await.is_err() {
        return oauth_fail("server_error", StatusCode::INTERNAL_SERVER_ERROR);
    }

    if approve {
        audit_mcp(
            &state,
            &ctx,
            Some(&current_user),
            "mcp.connect",
            "allow",
            None,
            None,
            "원격 MCP 연결 승인",
        )
        .await;
    }

    no_store_json(StatusCode::OK, json!({ "redirect_url": redirect_url }))
}

fn parse_form_body(headers: &HeaderMap, body: &Bytes) -> Result<HashMap<String, String>, Response> {
    let content_type = headers
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let media_type = content_type
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    if media_type != "application/x-www-form-urlencoded" || body.len() > 16384 {
        return Err(oauth_fail("invalid_request", StatusCode::BAD_REQUEST));
    }
    let Ok(raw) = std::str::from_utf8(body) else {
        return Err(oauth_fail("invalid_request", StatusCode::BAD_REQUEST));
    };
    parse_form(raw).ok_or_else(|| oauth_fail("invalid_request", StatusCode::BAD_REQUEST))
}

pub async fn oauth_token(
    State(state): State<McpState>,
    ext: Option<Extension<RequestContext>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let ctx = req_ctx(ext);
    let settings = McpSettings::from_config(&state.config);
    if let Err(resp) = require_ready(&state, &settings).await {
        return resp;
    }
    if let Err(resp) = check_origin(&headers, &settings) {
        return resp;
    }
    let input = match parse_form_body(&headers, &body) {
        Ok(f) => f,
        Err(resp) => return resp,
    };

    if headers.contains_key(AUTHORIZATION) || input.contains_key("client_secret") {
        return oauth_fail_audited(&state, &ctx, "invalid_client", StatusCode::UNAUTHORIZED).await;
    }
    let client_id = input.get("client_id").map(String::as_str).unwrap_or("");
    let client = match load_client(state.db.pool(), client_id).await {
        Ok(Some(c)) => c,
        Ok(None) => {
            return oauth_fail_audited(&state, &ctx, "invalid_client", StatusCode::UNAUTHORIZED)
                .await
        }
        Err(_) => return oauth_fail("server_error", StatusCode::INTERNAL_SERVER_ERROR),
    };

    let req_resource = input.get("resource").map(String::as_str).unwrap_or("");
    if req_resource != resource(&settings) {
        return oauth_fail_audited(&state, &ctx, "invalid_target", StatusCode::BAD_REQUEST).await;
    }
    let grant_type = input.get("grant_type").map(String::as_str).unwrap_or("");
    if !matches!(grant_type, "authorization_code" | "refresh_token") {
        return oauth_fail_audited(
            &state,
            &ctx,
            "unsupported_grant_type",
            StatusCode::BAD_REQUEST,
        )
        .await;
    }
    let client_grants: Vec<String> = client
        .grant_types
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    if !client_grants.iter().any(|g| g == grant_type) {
        return oauth_fail_audited(
            &state,
            &ctx,
            "unauthorized_client",
            StatusCode::BAD_REQUEST,
        )
        .await;
    }

    let mut tx = match state.db.pool().begin().await {
        Ok(t) => t,
        Err(_) => return oauth_fail("server_error", StatusCode::INTERNAL_SERVER_ERROR),
    };

    let (grant_id, scope_str) = if grant_type == "authorization_code" {
        let code = input.get("code").map(String::as_str).unwrap_or("");
        if !is_handle(code) {
            let _ = tx.rollback().await;
            return oauth_fail_audited(&state, &ctx, "invalid_grant", StatusCode::BAD_REQUEST)
                .await;
        }
        let code_hash = digest_hex(code);
        let row = match sqlx::query_as::<_, CodeLookupRow>(
            "SELECT c.grant_id, c.redirect_uri, c.challenge, c.used_at, \
                    g.user_id, g.client_id, g.security_epoch, g.scope, g.resource, g.revoked_at, \
                    (c.expires_at <= now() OR g.expires_at <= now()) AS is_expired \
             FROM public.mcp_codes c \
             JOIN public.mcp_grants g ON g.id = c.grant_id \
             WHERE c.code_hash = $1 FOR UPDATE OF c, g",
        )
        .bind(&code_hash)
        .fetch_optional(&mut *tx)
        .await
        {
            Ok(Some(r)) => r,
            Ok(None) => {
                let _ = tx.rollback().await;
                return oauth_fail_audited(&state, &ctx, "invalid_grant", StatusCode::BAD_REQUEST)
                    .await;
            }
            Err(_) => return oauth_fail("server_error", StatusCode::INTERNAL_SERVER_ERROR),
        };

        let req_redirect = input.get("redirect_uri").map(String::as_str).unwrap_or("");
        let verifier = input.get("code_verifier").map(String::as_str).unwrap_or("");
        let g_ok = grant_ok(
            &mut *tx,
            &settings,
            row.user_id,
            row.security_epoch,
            &row.scope,
            &row.resource,
            row.revoked_at,
            row.is_expired,
        )
        .await
        .unwrap_or(None);

        if row.client_id != client.id
            || row.used_at.is_some()
            || req_redirect != row.redirect_uri
            || !valid_redirect_for_uris(&settings, &client.redirect_uris, &row.redirect_uri)
            || !pkce_matches(verifier, &row.challenge)
            || g_ok.is_none()
        {
            let _ = tx.rollback().await;
            return oauth_fail_audited(&state, &ctx, "invalid_grant", StatusCode::BAD_REQUEST)
                .await;
        }

        if sqlx::query("UPDATE public.mcp_codes SET used_at = now() WHERE code_hash = $1")
            .bind(&code_hash)
            .execute(&mut *tx)
            .await
            .is_err()
        {
            let _ = tx.rollback().await;
            return oauth_fail("server_error", StatusCode::INTERNAL_SERVER_ERROR);
        }
        (row.grant_id, row.scope)
    } else {
        let refresh = input
            .get("refresh_token")
            .map(String::as_str)
            .unwrap_or("");
        if !is_refresh_token(refresh) {
            let _ = tx.rollback().await;
            return oauth_fail_audited(&state, &ctx, "invalid_grant", StatusCode::BAD_REQUEST)
                .await;
        }
        let refresh_hash = digest_hex(refresh);
        // Lock grant row first; all refresh/revoke operations serialize here.
        let grant_row = match sqlx::query_as::<_, RefreshGrantRow>(
            "SELECT g.id AS grant_id, g.user_id, g.client_id, g.security_epoch, g.scope, \
                    g.resource, g.revoked_at, (g.expires_at <= now()) AS is_expired \
             FROM public.mcp_grants g \
             JOIN public.mcp_tokens t ON t.grant_id = g.id \
             WHERE t.token_hash = $1 AND t.kind = 'refresh' FOR UPDATE OF g",
        )
        .bind(&refresh_hash)
        .fetch_optional(&mut *tx)
        .await
        {
            Ok(Some(r)) => r,
            Ok(None) => {
                let _ = tx.rollback().await;
                return oauth_fail_audited(&state, &ctx, "invalid_grant", StatusCode::BAD_REQUEST)
                    .await;
            }
            Err(_) => return oauth_fail("server_error", StatusCode::INTERNAL_SERVER_ERROR),
        };

        if grant_row.client_id != client.id {
            let _ = tx.rollback().await;
            return oauth_fail_audited(&state, &ctx, "invalid_grant", StatusCode::BAD_REQUEST)
                .await;
        }

        let token_state = match sqlx::query_as::<_, RefreshTokenStateRow>(
            "SELECT used_at, (expires_at <= now()) AS is_expired \
             FROM public.mcp_tokens WHERE token_hash = $1 FOR UPDATE",
        )
        .bind(&refresh_hash)
        .fetch_optional(&mut *tx)
        .await
        {
            Ok(Some(ts)) => ts,
            Ok(None) => {
                let _ = tx.rollback().await;
                return oauth_fail_audited(&state, &ctx, "invalid_grant", StatusCode::BAD_REQUEST)
                    .await;
            }
            Err(_) => return oauth_fail("server_error", StatusCode::INTERNAL_SERVER_ERROR),
        };

        if token_state.used_at.is_some() {
            let _ = sqlx::query(
                "UPDATE public.mcp_grants SET revoked_at = COALESCE(revoked_at, now()) WHERE id = $1",
            )
            .bind(grant_row.grant_id)
            .execute(&mut *tx)
            .await;
            let _ = tx.commit().await;
            let detail = json!({ "grant_id": grant_row.grant_id.to_string() });
            audit_mcp(
                &state,
                &ctx,
                None,
                "mcp.refresh",
                "deny",
                Some("reuse"),
                Some(&detail),
                "원격 MCP 리프레시 토큰 재사용 감지 및 회수",
            )
            .await;
            return oauth_fail("invalid_grant", StatusCode::BAD_REQUEST);
        }

        let g_ok = grant_ok(
            &mut *tx,
            &settings,
            grant_row.user_id,
            grant_row.security_epoch,
            &grant_row.scope,
            &grant_row.resource,
            grant_row.revoked_at,
            grant_row.is_expired,
        )
        .await
        .unwrap_or(None);

        if token_state.is_expired || g_ok.is_none() {
            let _ = tx.rollback().await;
            return oauth_fail_audited(&state, &ctx, "invalid_grant", StatusCode::BAD_REQUEST)
                .await;
        }
        if let Some(req_scope) = input.get("scope") {
            if req_scope != &grant_row.scope {
                let _ = tx.rollback().await;
                return oauth_fail_audited(&state, &ctx, "invalid_scope", StatusCode::BAD_REQUEST)
                    .await;
            }
        }
        if sqlx::query("UPDATE public.mcp_tokens SET used_at = now() WHERE token_hash = $1")
            .bind(&refresh_hash)
            .execute(&mut *tx)
            .await
            .is_err()
        {
            let _ = tx.rollback().await;
            return oauth_fail("server_error", StatusCode::INTERNAL_SERVER_ERROR);
        }
        (grant_row.grant_id, grant_row.scope)
    };

    let with_refresh = client_grants.iter().any(|g| g == "refresh_token");
    let access = format!("mcp_at_{}", random_handle());
    let access_hash = digest_hex(&access);
    let lifetime: i32 = match sqlx::query_scalar(
        "INSERT INTO public.mcp_tokens(token_hash, grant_id, kind, expires_at) \
         SELECT $1, id, 'access', LEAST(expires_at, now() + interval '10 minutes') \
         FROM public.mcp_grants WHERE id = $2 \
         RETURNING GREATEST(0, FLOOR(EXTRACT(EPOCH FROM (expires_at - now()))))::integer",
    )
    .bind(&access_hash)
    .bind(grant_id)
    .fetch_one(&mut *tx)
    .await
    {
        Ok(l) => l,
        Err(_) => {
            let _ = tx.rollback().await;
            return oauth_fail("server_error", StatusCode::INTERNAL_SERVER_ERROR);
        }
    };

    let mut payload = json!({
        "access_token": access,
        "token_type": "Bearer",
        "expires_in": lifetime,
        "scope": scope_str,
    });

    if with_refresh {
        let refresh = format!("mcp_rt_{}", random_handle());
        let refresh_hash = digest_hex(&refresh);
        if sqlx::query(
            "INSERT INTO public.mcp_tokens(token_hash, grant_id, kind, expires_at) \
             SELECT $1, id, 'refresh', expires_at FROM public.mcp_grants WHERE id = $2",
        )
        .bind(&refresh_hash)
        .bind(grant_id)
        .execute(&mut *tx)
        .await
        .is_err()
        {
            let _ = tx.rollback().await;
            return oauth_fail("server_error", StatusCode::INTERNAL_SERVER_ERROR);
        }
        if let Some(obj) = payload.as_object_mut() {
            obj.insert("refresh_token".to_string(), Value::String(refresh));
        }
    }

    let _ = sqlx::query(
        "DELETE FROM public.mcp_tokens WHERE grant_id = $1 AND kind = 'access' AND expires_at <= now()",
    )
    .bind(grant_id)
    .execute(&mut *tx)
    .await;

    if tx.commit().await.is_err() {
        return oauth_fail("server_error", StatusCode::INTERNAL_SERVER_ERROR);
    }

    no_store_json(StatusCode::OK, payload)
}

pub async fn oauth_revoke(
    State(state): State<McpState>,
    ext: Option<Extension<RequestContext>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let ctx = req_ctx(ext);
    let settings = McpSettings::from_config(&state.config);
    if let Err(resp) = require_ready(&state, &settings).await {
        return resp;
    }
    if let Err(resp) = check_origin(&headers, &settings) {
        return resp;
    }
    let input = match parse_form_body(&headers, &body) {
        Ok(f) => f,
        Err(resp) => return resp,
    };

    if headers.contains_key(AUTHORIZATION) || input.contains_key("client_secret") {
        return oauth_fail_audited(&state, &ctx, "invalid_client", StatusCode::UNAUTHORIZED).await;
    }
    let client_id = input.get("client_id").map(String::as_str).unwrap_or("");
    let client = match load_client(state.db.pool(), client_id).await {
        Ok(Some(c)) => c,
        Ok(None) => {
            return oauth_fail_audited(&state, &ctx, "invalid_client", StatusCode::UNAUTHORIZED)
                .await
        }
        Err(_) => return oauth_fail("server_error", StatusCode::INTERNAL_SERVER_ERROR),
    };

    let token = input.get("token").map(String::as_str).unwrap_or("");
    if !is_access_token(token) && !is_refresh_token(token) {
        return no_store_json(StatusCode::OK, json!({}));
    }

    let token_hash = digest_hex(token);
    let mut tx = match state.db.pool().begin().await {
        Ok(t) => t,
        Err(_) => return oauth_fail("server_error", StatusCode::INTERNAL_SERVER_ERROR),
    };

    #[derive(sqlx::FromRow)]
    struct RevokeRow {
        id: Uuid,
        user_id: i64,
    }
    let found = sqlx::query_as::<_, RevokeRow>(
        "SELECT g.id, g.user_id FROM public.mcp_grants g \
         JOIN public.mcp_tokens t ON t.grant_id = g.id \
         WHERE t.token_hash = $1 AND g.client_id = $2",
    )
    .bind(&token_hash)
    .bind(&client.id)
    .fetch_optional(&mut *tx)
    .await;

    let Ok(found) = found else {
        return oauth_fail("server_error", StatusCode::INTERNAL_SERVER_ERROR);
    };

    if let Some(row) = found {
        let _ = sqlx::query(
            "UPDATE public.mcp_grants SET revoked_at = COALESCE(revoked_at, now()) WHERE id = $1",
        )
        .bind(row.id)
        .execute(&mut *tx)
        .await;
        let revoked_user: Option<UserRow> = load_mcp_user(&mut *tx, row.user_id)
            .await
            .ok()
            .flatten()
            .map(|(u, _)| u);
        if tx.commit().await.is_err() {
            return oauth_fail("server_error", StatusCode::INTERNAL_SERVER_ERROR);
        }
        audit_mcp(
            &state,
            &ctx,
            revoked_user.as_ref(),
            "mcp.revoke",
            "allow",
            None,
            None,
            "원격 MCP 토큰 회수",
        )
        .await;
    } else if tx.commit().await.is_err() {
        return oauth_fail("server_error", StatusCode::INTERNAL_SERVER_ERROR);
    }

    no_store_json(StatusCode::OK, json!({}))
}

pub async fn mcp_connections_list(
    State(state): State<McpState>,
    ext: Option<Extension<RequestContext>>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    let ctx = req_ctx(ext);
    let settings = McpSettings::from_config(&state.config);
    let sess = match require_session(&state, &settings, &ctx, &headers, &uri, false, false).await {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let raw_q = uri.query().unwrap_or("");
    let pending_handle = if raw_q.is_empty() {
        None
    } else {
        let Some(q) = parse_form(raw_q) else {
            return oauth_fail("invalid_request", StatusCode::BAD_REQUEST);
        };
        if q.keys().any(|k| k != "pending") {
            return oauth_fail("invalid_request", StatusCode::BAD_REQUEST);
        }
        q.get("pending").cloned()
    };

    let status = mcp_status(&state.db, &settings).await;
    let iss = issuer(&settings);
    let res_url = resource(&settings);
    let csrf = csrf_token(&sess.session_id, &state.config.app_secret);
    let avail = available_scopes(&sess.user);

    let mut payload = json!({
        "enabled": status == "ready",
        "status": status,
        "issuer": iss,
        "resource": res_url,
        "user": {
            "username": sess.user.username,
            "display_name": sess.user.display_name,
        },
        "csrf_token": csrf,
        "available_scopes": avail,
        "connections": [],
        "pending": Value::Null,
        "metadata": {
            "protected_resource_url": if iss.is_empty() { String::new() } else { format!("{iss}/.well-known/oauth-protected-resource/mcp") },
            "authorization_server_url": if iss.is_empty() { String::new() } else { format!("{iss}/.well-known/oauth-authorization-server") },
        }
    });

    if status != "ready" {
        return no_store_json(StatusCode::OK, payload);
    }

    let rows = match sqlx::query_as::<_, GrantSummaryRow>(
        "SELECT g.id, c.name AS client_name, g.scope, g.created_at, g.expires_at, g.last_used_at \
         FROM public.mcp_grants g \
         JOIN public.mcp_clients c ON c.id = g.client_id \
         JOIN public.users u ON u.id = g.user_id \
         WHERE g.user_id = $1 AND g.revoked_at IS NULL \
           AND g.expires_at > now() AND g.security_epoch = u.mcp_security_epoch \
         ORDER BY g.created_at DESC LIMIT 100",
    )
    .bind(sess.user.id)
    .fetch_all(state.db.pool())
    .await
    {
        Ok(r) => r,
        Err(_) => return oauth_fail("server_error", StatusCode::INTERNAL_SERVER_ERROR),
    };

    let connections: Vec<Value> = rows
        .into_iter()
        .map(|r| {
            let scopes: Vec<&str> = r.scope.split(' ').collect();
            json!({
                "id": r.id,
                "client_name": r.client_name,
                "scopes": scopes,
                "created_at": r.created_at,
                "expires_at": r.expires_at,
                "last_used_at": r.last_used_at,
            })
        })
        .collect();
    if let Some(obj) = payload.as_object_mut() {
        obj.insert("connections".to_string(), Value::Array(connections));
    }

    if let Some(handle) = pending_handle {
        let mut tx = match state.db.pool().begin().await {
            Ok(t) => t,
            Err(_) => return oauth_fail("server_error", StatusCode::INTERNAL_SERVER_ERROR),
        };
        let pending = match claim_pending(&mut tx, &handle, &sess.session_id, sess.user.id).await {
            Ok(p) => p,
            Err(_) => return oauth_fail("server_error", StatusCode::INTERNAL_SERVER_ERROR),
        };
        if tx.commit().await.is_err() {
            return oauth_fail("server_error", StatusCode::INTERNAL_SERVER_ERROR);
        }
        let Some(p) = pending else {
            return oauth_fail("invalid_request", StatusCode::BAD_REQUEST);
        };
        let requested_scopes: Vec<&str> = p
            .request
            .get("scope")
            .and_then(Value::as_str)
            .unwrap_or("")
            .split(' ')
            .filter(|s| !s.is_empty())
            .collect();
        if let Some(obj) = payload.as_object_mut() {
            obj.insert(
                "pending".to_string(),
                json!({
                    "id": handle,
                    "client_name": p.client_name,
                    "requested_scopes": requested_scopes,
                    "expires_at": p.expires_at,
                }),
            );
        }
    }

    no_store_json(StatusCode::OK, payload)
}

pub async fn mcp_connections_delete(
    State(state): State<McpState>,
    ext: Option<Extension<RequestContext>>,
    headers: HeaderMap,
    uri: Uri,
    AxumPath(id_str): AxumPath<String>,
) -> Response {
    let ctx = req_ctx(ext);
    let settings = McpSettings::from_config(&state.config);
    let sess = match require_session(&state, &settings, &ctx, &headers, &uri, false, true).await {
        Ok(s) => s,
        Err(resp) => return resp,
    };
    if let Err(resp) = require_ready(&state, &settings).await {
        return resp;
    }

    let Ok(grant_id) = Uuid::parse_str(&id_str) else {
        return oauth_fail("not_found", StatusCode::NOT_FOUND);
    };
    if id_str.len() != 36 || id_str != grant_id.hyphenated().to_string() {
        return oauth_fail("not_found", StatusCode::NOT_FOUND);
    }

    let mut tx = match state.db.pool().begin().await {
        Ok(t) => t,
        Err(_) => return oauth_fail("server_error", StatusCode::INTERNAL_SERVER_ERROR),
    };
    let updated: Option<Uuid> = match sqlx::query_scalar(
        "UPDATE public.mcp_grants SET revoked_at = COALESCE(revoked_at, now()) \
         WHERE id = $1 AND user_id = $2 RETURNING id",
    )
    .bind(grant_id)
    .bind(sess.user.id)
    .fetch_optional(&mut *tx)
    .await
    {
        Ok(u) => u,
        Err(_) => return oauth_fail("server_error", StatusCode::INTERNAL_SERVER_ERROR),
    };
    if updated.is_none() {
        let _ = tx.rollback().await;
        return oauth_fail("not_found", StatusCode::NOT_FOUND);
    }
    if tx.commit().await.is_err() {
        return oauth_fail("server_error", StatusCode::INTERNAL_SERVER_ERROR);
    }

    audit_mcp(
        &state,
        &ctx,
        Some(&sess.user),
        "mcp.disconnect",
        "allow",
        None,
        None,
        "원격 MCP 연결 해제",
    )
    .await;

    no_store_json(StatusCode::OK, json!({ "ok": true }))
}

pub async fn mcp_connect_page(
    State(state): State<McpState>,
    ext: Option<Extension<RequestContext>>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    let ctx = req_ctx(ext);
    let settings = McpSettings::from_config(&state.config);
    let sess = match require_session(&state, &settings, &ctx, &headers, &uri, true, false).await {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let prefs = DesignPrefs::from_raw(
        parse_cookie(&headers, "qaredi_design").as_deref(),
        parse_cookie(&headers, "qaredi_theme").as_deref(),
        parse_cookie(&headers, "qaredi_wordmark").as_deref(),
        parse_cookie(&headers, "qaredi_motion").as_deref(),
        sess.user.high_contrast,
    );
    let html = render_mcp_connect_page(&state.config.public_assets_dir, &prefs, &sess.user);
    let mut res = (StatusCode::OK, Html(html)).into_response();
    res.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    res
}

fn render_mcp_connect_page(assets_dir: &Path, prefs: &DesignPrefs, user: &UserRow) -> String {
    let mut html_attrs = prefs.html_attrs();
    if user.high_contrast && !prefs.high_contrast {
        html_attrs.push_str(r#" data-contrast="high""#);
    }
    let favicon = escape_html(&asset_url(assets_dir, "moa-favicon.svg"));
    let app_css = escape_html(&asset_url(assets_dir, "app.css"));
    let design_css = escape_html(&asset_url(assets_dir, "design.css"));
    let moa_css = escape_html(&asset_url(assets_dir, "moa.css"));
    let design_js = escape_html(&asset_url(assets_dir, "design.js"));
    let mcp_css = escape_html(&asset_url(assets_dir, "mcp-connect.css"));
    let mcp_js = escape_html(&asset_url(assets_dir, "mcp-connect.js"));
    let member_js = escape_html(&asset_url(assets_dir, "member.js"));
    let guide_css = escape_html(&asset_url(assets_dir, "usage-guide.css"));
    let guide_js = escape_html(&asset_url(assets_dir, "usage-guide.js"));
    let wm = render_wordmark(true, true);

    let mut out = String::with_capacity(8192);
    let _ = write!(
        out,
        r##"<!doctype html><html lang="ko"{html_attrs}><head>
<meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><meta name="color-scheme" content="light dark">
<title>ChatGPT 연결 · 모아</title>
<link rel="icon" type="image/svg+xml" href="{favicon}">
<link rel="stylesheet" href="{app_css}">
<link rel="stylesheet" href="{design_css}">
<link rel="stylesheet" href="{moa_css}">
<script defer src="{design_js}"></script>
<link rel="stylesheet" href="{mcp_css}">
<script defer src="{mcp_js}"></script>
<script defer src="{member_js}"></script>
</head><body class="moa-site" data-service="assistant" data-member-page="mcp-connect" data-base="/tbox">
<a class="skip" href="#member-main">본문으로 건너뛰기</a>
<header class="moa-nav"><a class="moa-logo" href="/">{wm}<span class="moa-logo-note">우리 회사의 일과 자료를 한곳에 모아.</span></a><nav aria-label="주 메뉴"><a href="/">모아 홈</a><a href="/community/">업무</a><a href="/tbox/messages">메신저</a><a href="/tbox/settings">내 계정</a></nav><p class="legal-links"><a href="/tbox/privacy"><strong>개인정보 처리방침</strong></a> · <a href="/tbox/terms">이용약관</a></p></header>
<main id="member-main" class="moa-member-main">
<link rel="stylesheet" href="{guide_css}">
<div id="usage-guide-root" data-base="/community" data-app-base="/tbox">
  <button class="usage-guide-launch" type="button" data-usage-guide-open aria-label="사용 안내 열기">? <span>사용 안내</span></button>
  <p class="usage-guide-notice" id="usage-guide-notice" role="status" hidden></p>
</div>
<script defer src="{guide_js}"></script>
<div id="mcp-connect" class="mcp-connect-layout">
  <header class="page-head">
    <div class="page-head__text">
      <h1 class="page-head__title">ChatGPT에 모아 연결하기</h1>
      <p class="page-head__sub">ChatGPT에서 내 글·사진을 살펴보고, 허용한 경우 글·여행 계획·업무 문서를 갱신합니다.</p>
    </div>
  </header>
  <p>원격 MCP(외부 도구 연결)를 사용합니다. AI 모델은 ChatGPT에서 선택하고 실행하므로 이 연결에는 OpenAI API 키가 필요하지 않습니다.</p>
  <p id="member-status" role="status" aria-live="polite">로그인과 연결 설정을 확인하고 있습니다…</p>
  <p id="mcp-error" class="msg" role="alert" hidden></p>
  <p id="mcp-login-help" class="notice notice--recommend" hidden>로그인 상태를 다시 확인해 주세요. <a href="/tbox/login?to=%2Ftbox%2Fmcp-connect">다시 로그인하기</a>. 승인 요청이 끝났다면 ChatGPT에서 연결을 다시 시작하세요.</p>
  <noscript><p class="notice">연결 상태 확인과 승인을 위해 JavaScript를 켠 뒤 다시 열어 주세요.</p></noscript>
  <div class="grid-2">
    <section class="panel span-all" aria-labelledby="mcp-ready-title">
      <div class="panel__head">
        <h2 id="mcp-ready-title" class="panel__title">연결 준비</h2>
        <p class="panel__sub">현재 로그인한 모아 계정에만 연결합니다.</p>
      </div>
      <div class="info-grid">
        <div class="info-item"><span class="field__label">내 계정</span><strong id="mcp-account" class="info-item__value">확인 중</strong></div>
        <div class="info-item"><span class="field__label">서버 상태</span><span id="mcp-readiness" class="info-item__value">확인 중</span></div>
      </div>
      <p id="mcp-readiness-note" class="help">서버 설정 확인은 실제 ChatGPT 연결 확인과 다릅니다.</p>
      <label class="field"><span class="field__label">ChatGPT에 입력할 연결 주소</span><input id="mcp-resource" type="url" readonly spellcheck="false" autocomplete="off" aria-describedby="mcp-copy-help" value=""></label>
      <div class="form-actions"><button id="mcp-copy" class="btn btn--quiet" type="button" disabled>연결 주소 복사하기</button><button id="mcp-refresh" class="btn btn--quiet" type="button" disabled>상태 다시 확인하기</button></div>
      <p id="mcp-copy-help" class="help">복사하는 것은 공개 연결 주소 하나입니다. 비밀번호·키·프로그램 토큰을 붙여 넣지 마세요.</p>
      <details id="mcp-metadata" hidden><summary>연결 검색 정보 주소 보기</summary><p class="help">ChatGPT가 서버의 로그인 방식을 찾는 공개 주소입니다. 표시되는 주소는 서버 설정 기준이며, 외부에서의 접속 여부는 여기서 검증하지 않습니다.</p><ul class="list"><li class="list__item"><a id="mcp-resource-metadata" target="_blank" rel="noopener noreferrer">보호된 리소스 정보</a></li><li class="list__item"><a id="mcp-oauth-metadata" target="_blank" rel="noopener noreferrer">로그인 서버 정보</a></li></ul></details>
    </section>
    <section id="mcp-consent" class="panel span-all" aria-labelledby="mcp-consent-title" hidden>
      <div class="panel__head"><h2 id="mcp-consent-title" class="panel__title">연결 권한 승인</h2><p class="panel__sub"><strong id="mcp-client"></strong>에서 연결을 요청했습니다. 앱이 요청한 범위 안에서 필요한 권한만 선택하세요.</p></div>
      <p>연결할 계정: <strong id="mcp-consent-account"></strong></p>
      <form id="mcp-consent-form" class="form">
        <fieldset class="panel panel--tight"><legend>ChatGPT에 허용할 권한</legend><div id="mcp-scopes" class="form"></div></fieldset>
        <p id="mcp-write-note" class="notice notice--recommend" hidden>쓰기 권한을 허용하면 ChatGPT가 내 글·여행 계획 또는 편집 권한이 있는 업무 문서를 저장할 수 있습니다. 저장 전에 내용을 읽고 확인하도록 요청하세요. 이미 공유한 글이나 업무 문서를 수정하면 함께 보는 사람에게도 변경 내용이 보입니다.</p>
        <p class="help">사진은 따로 허용해야 합니다. 이 승인 자체로 글·사진·여행 계획을 저장하거나 공개하지 않습니다. 언제든 아래 연결 목록에서 해제할 수 있습니다.</p>
        <p id="mcp-consent-expiry" class="help"></p>
        <div class="form-actions"><button id="mcp-deny" class="btn btn--quiet" type="button">허용하지 않기</button><button id="mcp-approve" class="btn" type="submit">선택한 권한으로 연결 승인하기</button></div>
      </form>
    </section>
    <section class="panel" aria-labelledby="mcp-guide-title">
      <div class="panel__head"><h2 id="mcp-guide-title" class="panel__title">ChatGPT에서 시작하기</h2><p class="panel__sub">먼저 위 서버 상태가 준비됨인지 확인하세요.</p></div>
      <ol class="notice__list"><li>연결 주소를 복사합니다.</li><li>ChatGPT의 설정에서 앱·커넥터 또는 개발자 모드의 사용자 지정 연결 추가 기능을 찾습니다.</li><li>원격 MCP 서버 주소에 복사한 주소를 입력하고 연결을 시작합니다.</li><li>모아 로그인 화면이 열리면 로그인한 계정과 요청 권한을 확인하고 승인합니다.</li><li>ChatGPT로 돌아가 이 연결을 선택한 뒤 “내 최근 글을 보여 줘”처럼 읽기부터 확인합니다.</li></ol>
      <p class="notice notice--recommend">ChatGPT의 메뉴 이름·제공 요금제·조직 관리자 설정에 따라 추가 방법이 달라집니다. 모바일 앱과 모바일 브라우저의 연결 추가·사용 가능 여부는 실제 계정에서 확인해야 합니다. 이 화면만으로 휴대폰 지원을 확인할 수는 없습니다.</p>
      <p class="help">휴대폰에 연결 추가 메뉴가 없다면 ChatGPT 웹 설정도 확인하세요. 메뉴가 없거나 조직에서 막았다면 해당 계정에서는 연결을 추가할 수 없을 수 있습니다.</p>
    </section>
    <section class="panel" aria-labelledby="mcp-scope-guide-title">
      <div class="panel__head"><h2 id="mcp-scope-guide-title" class="panel__title">권한별로 가능한 일</h2><p class="panel__sub">읽기가 기본입니다. 사진·쓰기·여행은 승인 화면에서 선택합니다.</p></div>
      <ul class="list">
        <li class="list__item"><strong>내 글 읽기</strong><div class="list__body">내가 쓴 글의 목록과 본문을 읽습니다.</div></li>
        <li class="list__item"><strong>내 사진 읽기</strong><div class="list__body">내 글에 현재 첨부된 사진의 축소본을 ChatGPT로 보냅니다. 원본 파일 주소는 제공하지 않습니다.</div></li>
        <li class="list__item"><strong>내 글 쓰기</strong><div class="list__body">새 비공개 글을 만들거나 내 글을 수정합니다. 삭제·공개 범위 변경은 포함하지 않습니다.</div></li>
        <li class="list__item"><strong>여행 계획 읽기·쓰기</strong><div class="list__body">읽기와 저장 권한을 따로 고릅니다. 저장 권한에는 여행 계획 읽기가 필요합니다.</div></li>
      </ul>
      <p class="help">허용한 내용은 요청할 때 ChatGPT로 전달됩니다. 동영상은 정보만 읽으며, 사진 편집이나 동영상 분석을 제공하는 연결은 아닙니다.</p>
    </section>
    <section class="panel span-all" aria-labelledby="mcp-connections-title">
      <div class="panel__head"><h2 id="mcp-connections-title" class="panel__title">내가 승인한 연결</h2><p class="panel__sub">모아에 기록된 승인 목록입니다. ChatGPT의 현재 온라인 상태를 뜻하지 않습니다. 연결을 해제하면 이후 접근을 차단하며 모아의 원본 글·사진은 유지됩니다.</p></div>
      <p id="mcp-connections-empty" class="muted" hidden>승인한 연결이 없습니다. ChatGPT에서 연결 추가를 시작하세요.</p>
      <ul id="mcp-connections" class="list" hidden></ul>
      <p class="help">연결 해제는 이미 ChatGPT에 전달된 내용을 삭제하지 않습니다. 필요한 경우 ChatGPT에서도 해당 대화·연결을 관리하세요.</p>
    </section>
  </div>
  <p><a href="/tbox/settings">내 계정으로 돌아가기</a></p>
</div>
</main></body></html>"##
    );
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_settings() -> McpSettings {
        McpSettings {
            app_url: "https://moa.qaredi.com".to_string(),
            remote_enabled: true,
            redirect_uris_raw: r#"["https://chatgpt.com/connector_platform_oauth_redirect"]"#
                .to_string(),
            loopback_enabled: false,
        }
    }

    #[test]
    fn pkce_s256_verifies_valid_and_rejects_bad() {
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
        assert!(pkce_matches(verifier, &challenge));
        assert!(!pkce_matches("too_short", &challenge));
        assert!(!pkce_matches(verifier, "invalid_challenge"));
        let mut wrong = challenge.clone();
        wrong.replace_range(0..1, if wrong.starts_with('A') { "B" } else { "A" });
        assert!(!pkce_matches(verifier, &wrong));
    }

    #[test]
    fn metadata_matches_rfc_contracts() {
        let settings = test_settings();
        let prm = metadata_json(&settings, false);
        assert_eq!(prm["resource"], "https://moa.qaredi.com/mcp");
        assert_eq!(prm["authorization_servers"][0], "https://moa.qaredi.com");
        assert_eq!(prm["bearer_methods_supported"][0], "header");

        let as_meta = metadata_json(&settings, true);
        assert_eq!(as_meta["issuer"], "https://moa.qaredi.com");
        assert_eq!(
            as_meta["authorization_endpoint"],
            "https://moa.qaredi.com/tbox/oauth/authorize"
        );
        assert_eq!(
            as_meta["token_endpoint"],
            "https://moa.qaredi.com/tbox/oauth/token"
        );
        assert_eq!(
            as_meta["registration_endpoint"],
            "https://moa.qaredi.com/tbox/oauth/register"
        );
        assert_eq!(
            as_meta["revocation_endpoint"],
            "https://moa.qaredi.com/tbox/oauth/revoke"
        );
        assert_eq!(as_meta["code_challenge_methods_supported"][0], "S256");
    }

    #[test]
    fn scopes_and_redirect_validation_enforce_constraints() {
        assert_eq!(
            parse_scopes("work.read memories.read"),
            Some(vec!["memories.read", "work.read"])
        );
        assert!(parse_scopes("work.read").is_none()); // missing memories.read
        assert!(parse_scopes("memories.read work.write").is_none()); // missing work.read
        assert!(parse_scopes("memories.read travel.write").is_none()); // missing travel.read
        assert!(parse_scopes("memories.read memories.read").is_none()); // duplicate

        let mut settings = test_settings();
        assert!(redirect_allowed(
            &settings,
            "https://chatgpt.com/connector_platform_oauth_redirect"
        ));
        assert!(!redirect_allowed(&settings, "http://127.0.0.1:8765/callback"));
        settings.loopback_enabled = true;
        assert!(redirect_allowed(&settings, "http://127.0.0.1:8765/callback"));
        assert!(!redirect_allowed(&settings, "http://127.0.0.1:8765/other"));
        assert!(!redirect_allowed(&settings, "http://127.0.0.1:0/callback"));
    }

    #[test]
    fn form_parser_rejects_malformed_and_duplicates() {
        let ok = parse_form("grant_type=authorization_code&code=abc%20def").unwrap();
        assert_eq!(ok.get("grant_type").unwrap(), "authorization_code");
        assert_eq!(ok.get("code").unwrap(), "abc def");
        assert!(parse_form("a=1&a=2").is_none());
        assert!(parse_form("bad%ZZ=1").is_none());
        assert!(parse_form("Upper=1").is_none());
        assert!(parse_form("").is_none());
    }
}

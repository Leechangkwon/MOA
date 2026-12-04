use axum::extract::{Extension, Path as AxumPath, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use std::collections::HashMap;
use moa_core::authz::{
    can_open_session_by_token, next_forced_step, normalize_scope, scope_atoms,
    scope_has_session_open, token_scope_allows, token_scopes_for, uploadable_levels,
    PermissionSpec, ROLE_GUEST,
};
use moa_core::security::{
    sha256_hex, verify_argon2id_password, MAX_PASSWORD_BYTES, TOKEN_SESSION_MAX_HOURS,
};
use moa_core::totp;
use moa_core::webauthn::b64u_encode;
use moa_db::audit::AuditInput;
use moa_db::models::UserRow;
use moa_db::tokens::IssueTokenError;
use rand::rngs::OsRng;
use rand::RngCore;
use serde::Deserialize;
use serde_json::json;

use crate::middleware::{
    append_session_cookies, redirect_found, require_admin_sudo, require_gated_api_session,
    resolve_session_with_ip, RequestContext,
};
use crate::router::AppState;

const TOKEN_MAX_LIVE: usize = 5;
const TOKEN_TTL_DAYS: i32 = 180;
const TOKEN_CHARS: usize = 48;

#[derive(Debug, Clone)]
pub struct ApiTokenUser {
    pub user: UserRow,
    pub scope: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IssueTokenRequest {
    pub name: String,
    pub purpose: String,
    pub scope: serde_json::Value,
    pub password: String,
    pub otp: String,
}

fn json_err(status: StatusCode, msg: &'static str) -> Response {
    (status, Json(json!({ "error": msg }))).into_response()
}

pub fn has_api_token_header(headers: &HeaderMap) -> bool {
    headers.contains_key("x-api-token")
}

async fn audit_token_deny(
    state: &AppState,
    ctx: &RequestContext,
    actor: Option<&UserRow>,
    route_pattern: &str,
    reason: &str,
    detail: Option<&serde_json::Value>,
) {
    let _ = state
        .db
        .insert_audit_log(
            &AuditInput {
                request_id: ctx.request_id,
                actor_id: actor.map(|u| u.id),
                actor_name: actor.map(|u| u.username.as_str()),
                actor_role: actor.map(|u| u.role.as_str()),
                action: "auth.token",
                target_type: Some("system"),
                target_id: None,
                target_name: Some(route_pattern),
                access_level: None,
                result: "deny",
                reason: Some(reason),
                ip: ctx.client_ip.as_deref(),
                user_agent: ctx.user_agent.as_deref(),
                detail,
                summary: "API 토큰 인증 거부",
            },
            &state.config.audit_log_file,
        )
        .await;
}

/// Validates `X-API-Token` against `api_tokens` (SHA-256) matching `src/Auth.php::requireApiToken`.
pub async fn require_api_token(
    state: &AppState,
    ctx: &RequestContext,
    headers: &HeaderMap,
    route_pattern: &str,
    required_scope: Option<&str>,
) -> Result<ApiTokenUser, Response> {
    let Some(raw_token) = headers
        .get("x-api-token")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        audit_token_deny(state, ctx, None, route_pattern, "missing_header", None).await;
        return Err(json_err(StatusCode::UNAUTHORIZED, "X-API-Token 헤더가 없습니다"));
    };

    if raw_token.len() > 256 {
        audit_token_deny(state, ctx, None, route_pattern, "bad_token", None).await;
        return Err(json_err(StatusCode::UNAUTHORIZED, "API 토큰이 올바르지 않습니다"));
    }

    let token_hash = sha256_hex(raw_token.as_bytes());
    let Ok(found) = state
        .db
        .lookup_api_token(&token_hash, ctx.client_ip.as_deref())
        .await
    else {
        return Err(json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"));
    };

    let Some(tok) = found else {
        audit_token_deny(state, ctx, None, route_pattern, "bad_token", None).await;
        return Err(json_err(StatusCode::UNAUTHORIZED, "API 토큰이 올바르지 않습니다"));
    };

    if tok.is_expired {
        let detail = json!({ "token_id": tok.id, "token_scope": tok.scope });
        audit_token_deny(state, ctx, None, route_pattern, "token_expired", Some(&detail)).await;
        return Err(json_err(StatusCode::UNAUTHORIZED, "만료된 API 토큰입니다"));
    }

    if !tok.ip_ok {
        let detail = json!({ "token_id": tok.id, "token_scope": tok.scope });
        audit_token_deny(state, ctx, None, route_pattern, "ip_mismatch", Some(&detail)).await;
        return Err((
            StatusCode::UNAUTHORIZED,
            Json(json!({
                "error": "발급한 PC에서만 사용할 수 있는 토큰입니다",
                "code": "token_ip_mismatch",
            })),
        )
            .into_response());
    }

    let Ok(Some(user_auth)) = state.db.find_user_auth_by_id(tok.user_id).await else {
        audit_token_deny(state, ctx, None, route_pattern, "user_disabled", None).await;
        return Err(json_err(StatusCode::FORBIDDEN, "권한이 없습니다"));
    };

    let forced_next = next_forced_step(
        &user_auth.role,
        user_auth.must_change_password,
        user_auth.mfa_enabled,
        user_auth.mfa_recovery_required,
    );
    if !user_auth.is_active || user_auth.is_expired || forced_next.is_some() {
        let u: UserRow = user_auth.into();
        audit_token_deny(state, ctx, Some(&u), route_pattern, "user_disabled", None).await;
        return Err(json_err(StatusCode::FORBIDDEN, "권한이 없습니다"));
    }

    let user: UserRow = user_auth.into();
    if let Some(req_atom) = required_scope {
        if !token_scope_allows(&tok.scope, req_atom) {
            let detail = json!({
                "token_id": tok.id,
                "token_scope": tok.scope,
                "required_scope": req_atom,
            });
            audit_token_deny(state, ctx, Some(&user), route_pattern, "scope_denied", Some(&detail)).await;
            return Err(json_err(StatusCode::FORBIDDEN, "토큰 범위가 부족합니다"));
        }
    }

    let _ = state.db.touch_api_token(tok.id).await;

    Ok(ApiTokenUser {
        user,
        scope: tok.scope,
    })
}

pub async fn get_whoami(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let tok = match require_api_token(&state, &ctx, &headers, "GET /api/whoami", None).await {
        Ok(t) => t,
        Err(res) => return res,
    };

    let Ok(perms) = state.db.list_permissions(&tok.user.role).await else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    };
    let perm_specs: Vec<PermissionSpec> = perms
        .into_iter()
        .map(|p| PermissionSpec {
            access_level: p.access_level,
            can_read: p.can_read,
            can_upload: p.can_upload,
        })
        .collect();

    (
        StatusCode::OK,
        Json(json!({
            "username": tok.user.username,
            "role": tok.user.role,
            "team_id": tok.user.team_id,
            "upload_levels": uploadable_levels(&perm_specs),
            "token_scope": tok.scope,
            "token_scopes_held": scope_atoms(&tok.scope),
        })),
    )
        .into_response()
}

pub async fn get_me_api_tokens(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let sess =
        match require_gated_api_session(&state, &ctx, &headers, "GET /api/me/api-tokens", false)
            .await
        {
            Ok(s) => s,
            Err(res) => return res,
        };

    let Ok(rows) = state.db.list_user_api_tokens(sess.user.id).await else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    };

    let tokens: Vec<serde_json::Value> = rows
        .into_iter()
        .map(|r| {
            json!({
                "id": r.id,
                "name": r.name,
                "hint": r.hint.trim_end(),
                "purpose": r.reason_text,
                "scope": r.scope,
                "scopes": scope_atoms(&r.scope),
                "created_at": r.created_at,
                "expires_at": r.expires_at,
                "expires_soon": r.expires_soon,
                "last_used_at": r.last_used_at,
                "revoked_at": r.revoked_at,
                "bound_ip": r.bound_ip,
            })
        })
        .collect();

    (StatusCode::OK, Json(json!({ "tokens": tokens }))).into_response()
}

fn generate_token_48() -> Option<String> {
    let mut out = String::with_capacity(TOKEN_CHARS);
    const ALNUM: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    let mut buf = [0u8; 64];
    while out.len() < TOKEN_CHARS {
        OsRng.fill_bytes(&mut buf);
        for &b in &buf {
            if b < 248 {
                let ch = ALNUM[(b as usize) % ALNUM.len()] as char;
                out.push(ch);
                if out.len() == TOKEN_CHARS {
                    break;
                }
            }
        }
    }
    Some(out)
}

pub async fn post_me_api_token(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Json(payload): Json<IssueTokenRequest>,
) -> Response {
    let sess =
        match require_gated_api_session(&state, &ctx, &headers, "POST /api/me/api-tokens", true)
            .await
        {
            Ok(s) => s,
            Err(res) => return res,
        };

    let reject = |reason: &'static str, count_fail: bool| {
        let state = state.clone();
        let ctx = ctx.clone();
        let sess = sess.clone();
        async move {
            let _ = state
                .db
                .insert_audit_log(
                    &AuditInput {
                        request_id: ctx.request_id,
                        actor_id: Some(sess.user.id),
                        actor_name: Some(&sess.user.username),
                        actor_role: Some(&sess.user.role),
                        action: "api_token.issue",
                        target_type: Some("user"),
                        target_id: Some(sess.user.id),
                        target_name: Some(&sess.user.username),
                        access_level: None,
                        result: "deny",
                        reason: Some(reason),
                        ip: ctx.client_ip.as_deref(),
                        user_agent: ctx.user_agent.as_deref(),
                        detail: None,
                        summary: "개인 API 토큰 발급 거부",
                    },
                    &state.config.audit_log_file,
                )
                .await;
            if count_fail {
                let _ = state.db.record_failed_login(sess.user.id).await;
            }
            json_err(StatusCode::BAD_REQUEST, "잘못된 요청입니다")
        }
    };

    let name = payload.name.trim().to_string();
    if name.is_empty()
        || name.chars().count() > 50
        || name.chars().any(|c| c.is_control() || c == '/' || c == '\\')
    {
        return reject("bad_request", false).await;
    }

    let purpose = payload.purpose.trim().to_string();
    if purpose.is_empty() || purpose.chars().count() > 500 {
        return reject("bad_request", false).await;
    }

    let raw_atoms: Vec<String> = match &payload.scope {
        serde_json::Value::String(s) if s.len() <= 200 => {
            s.split('+').map(|v| v.trim().to_string()).collect()
        }
        serde_json::Value::Array(arr) => {
            let mut v = Vec::with_capacity(arr.len());
            for item in arr {
                let Some(s) = item.as_str() else {
                    return reject("bad_request", false).await;
                };
                v.push(s.to_string());
            }
            v
        }
        _ => return reject("bad_request", false).await,
    };

    let Ok(scope) = normalize_scope(&raw_atoms) else {
        return reject("bad_request", false).await;
    };

    let Ok(perms) = state.db.list_permissions(&sess.user.role).await else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    };
    let perm_specs: Vec<PermissionSpec> = perms
        .into_iter()
        .map(|p| PermissionSpec {
            access_level: p.access_level,
            can_read: p.can_read,
            can_upload: p.can_upload,
        })
        .collect();
    let allowed_atoms = token_scopes_for(&perm_specs, sess.user.mfa_enabled);
    for atom in scope_atoms(&scope) {
        if !allowed_atoms.contains(&atom) {
            return reject("bad_request", false).await;
        }
    }

    let has_session_open = scope_has_session_open(&scope);
    if has_session_open && sess.user.role == ROLE_GUEST {
        return reject("bad_request", false).await;
    }
    let bound_ip = if has_session_open {
        let Some(ip) = ctx.client_ip.as_deref() else {
            return json_err(StatusCode::BAD_REQUEST, "접속 IP 를 알 수 없어 발급하지 않습니다");
        };
        Some(ip.to_string())
    } else {
        None
    };

    let otp = payload.otp.trim();
    if payload.password.is_empty()
        || payload.password.len() > MAX_PASSWORD_BYTES
        || otp.len() != 6
        || !otp.bytes().all(|b| b.is_ascii_digit())
    {
        return reject("bad_request", false).await;
    }

    if !sess.user.mfa_enabled {
        return json_err(StatusCode::FORBIDDEN, "권한이 없습니다");
    }

    if !verify_argon2id_password(&payload.password, &sess.user.password_hash) {
        return reject("bad_credentials", true).await;
    }

    let Some(secret) = sess.user.mfa_secret.as_deref() else {
        return json_err(StatusCode::FORBIDDEN, "권한이 없습니다");
    };
    let now_ts = chrono::Utc::now().timestamp();
    let matched_step = match totp::verify_step(secret, otp, 1, now_ts) {
        Some(step) => {
            if sess.user.mfa_last_step.is_some_and(|prev| step <= prev) {
                return reject("code_reused", true).await;
            }
            step
        }
        None => return reject("bad_code", true).await,
    };

    let _ = state.db.mark_mfa_step(sess.user.id, matched_step).await;

    let Some(plain) = generate_token_48() else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    };
    let token_hash = sha256_hex(plain.as_bytes());
    let hint: String = plain.chars().take(6).collect();

    let issued = match state
        .db
        .issue_personal_api_token(
            sess.user.id,
            &name,
            &token_hash,
            &hint,
            &purpose,
            &scope,
            TOKEN_TTL_DAYS,
            bound_ip.as_deref(),
            has_session_open,
        )
        .await
    {
        Ok(res) => res,
        Err(IssueTokenError::LimitExceeded) => {
            let _ = TOKEN_MAX_LIVE;
            return reject("limit_exceeded", false).await;
        }
        Err(IssueTokenError::OneSessionOpenConflict) => {
            return json_err(
                StatusCode::CONFLICT,
                "다른 발급과 겹쳤습니다 — 잠시 뒤 다시 발급하세요",
            );
        }
        Err(IssueTokenError::Db(_)) => {
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
        }
    };

    for (old_id, old_name) in &issued.replaced {
        let detail = json!({ "token_id": old_id, "token_name": old_name });
        let _ = state
            .db
            .insert_audit_log(
                &AuditInput {
                    request_id: ctx.request_id,
                    actor_id: Some(sess.user.id),
                    actor_name: Some(&sess.user.username),
                    actor_role: Some(&sess.user.role),
                    action: "api_token.revoke",
                    target_type: Some("user"),
                    target_id: Some(sess.user.id),
                    target_name: Some(&sess.user.username),
                    access_level: None,
                    result: "allow",
                    reason: Some("replaced"),
                    ip: ctx.client_ip.as_deref(),
                    user_agent: ctx.user_agent.as_deref(),
                    detail: Some(&detail),
                    summary: "기존 로그인 전용 API 토큰 교체 회수",
                },
                &state.config.audit_log_file,
            )
            .await;
    }

    let mut issue_detail = json!({
        "token_id": issued.id,
        "token_name": name,
        "token_scope": scope,
        "reason_text": purpose,
        "otp_verified": true,
    });
    if let Some(ref ip) = bound_ip {
        if let Some(obj) = issue_detail.as_object_mut() {
            obj.insert("bound_ip".to_string(), json!(ip));
        }
    }
    let _ = state
        .db
        .insert_audit_log(
            &AuditInput {
                request_id: ctx.request_id,
                actor_id: Some(sess.user.id),
                actor_name: Some(&sess.user.username),
                actor_role: Some(&sess.user.role),
                action: "api_token.issue",
                target_type: Some("user"),
                target_id: Some(sess.user.id),
                target_name: Some(&sess.user.username),
                access_level: None,
                result: "allow",
                reason: None,
                ip: ctx.client_ip.as_deref(),
                user_agent: ctx.user_agent.as_deref(),
                detail: Some(&issue_detail),
                summary: "개인 API 토큰 발급",
            },
            &state.config.audit_log_file,
        )
        .await;

    let mut resp = json!({
        "id": issued.id,
        "name": name,
        "hint": hint,
        "scope": scope,
        "scopes": scope_atoms(&scope),
        "expires_at": issued.expires_at,
        "token": plain,
    });
    if has_session_open {
        if let Some(obj) = resp.as_object_mut() {
            obj.insert("bound_ip".to_string(), json!(bound_ip));
            obj.insert("revoked_previous".to_string(), json!(issued.replaced.len()));
        }
    }

    (StatusCode::CREATED, Json(resp)).into_response()
}

pub async fn revoke_me_api_token(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(tid): AxumPath<i64>,
) -> Response {
    let sess = match require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "DELETE /api/me/api-tokens/{num}",
        true,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };

    revoke_token_common(&state, &ctx, &sess.user, &sess.user, tid, sess.user.id).await
}

pub async fn get_user_api_tokens(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(uid): AxumPath<i64>,
) -> Response {
    if let Err(res) = require_admin_sudo(
        &state,
        &ctx,
        &headers,
        "user.manage",
        "GET /api/users/{num}/api-tokens",
        false,
        None,
        None,
        false,
    )
    .await
    {
        return res;
    }

    let Ok(Some(_)) = state.db.find_user_by_id(uid).await else {
        return json_err(StatusCode::NOT_FOUND, "찾을 수 없습니다");
    };
    let Ok(rows) = state.db.list_user_api_tokens(uid).await else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    };

    let tokens: Vec<serde_json::Value> = rows
        .into_iter()
        .map(|r| {
            json!({
                "id": r.id,
                "name": r.name,
                "hint": r.hint.trim_end(),
                "scope": r.scope,
                "scopes": scope_atoms(&r.scope),
                "created_at": r.created_at,
                "expires_at": r.expires_at,
                "last_used_at": r.last_used_at,
                "revoked_at": r.revoked_at,
                "bound_ip": r.bound_ip,
            })
        })
        .collect();

    (StatusCode::OK, Json(json!({ "tokens": tokens }))).into_response()
}

pub async fn revoke_user_api_token(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath((uid, tid)): AxumPath<(i64, i64)>,
) -> Response {
    let admin = match require_admin_sudo(
        &state,
        &ctx,
        &headers,
        "user.manage",
        "DELETE /api/users/{num}/api-tokens/{num}",
        false,
        None,
        None,
        true,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };

    let Ok(Some(target)) = state.db.find_user_by_id(uid).await else {
        return json_err(StatusCode::NOT_FOUND, "찾을 수 없습니다");
    };

    revoke_token_common(&state, &ctx, &admin.user, &target, tid, uid).await
}

async fn revoke_token_common(
    state: &AppState,
    ctx: &RequestContext,
    actor: &UserRow,
    target_user: &UserRow,
    tid: i64,
    uid: i64,
) -> Response {
    let Ok(found) = state.db.find_user_api_token_basic(tid, uid).await else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    };
    let Some((_id, name, revoked_at)) = found else {
        return json_err(StatusCode::NOT_FOUND, "찾을 수 없습니다");
    };
    if revoked_at.is_some() {
        return json_err(StatusCode::BAD_REQUEST, "잘못된 요청입니다");
    }

    match state.db.revoke_api_token(tid, uid, actor.id).await {
        Ok(true) => {}
        Ok(false) => return json_err(StatusCode::BAD_REQUEST, "잘못된 요청입니다"),
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    }

    let detail = json!({ "token_id": tid, "token_name": name });
    let _ = state
        .db
        .insert_audit_log(
            &AuditInput {
                request_id: ctx.request_id,
                actor_id: Some(actor.id),
                actor_name: Some(&actor.username),
                actor_role: Some(&actor.role),
                action: "api_token.revoke",
                target_type: Some("user"),
                target_id: Some(target_user.id),
                target_name: Some(&target_user.username),
                access_level: None,
                result: "allow",
                reason: None,
                ip: ctx.client_ip.as_deref(),
                user_agent: ctx.user_agent.as_deref(),
                detail: Some(&detail),
                summary: "API 토큰 회수",
            },
            &state.config.audit_log_file,
        )
        .await;

    (StatusCode::OK, Json(json!({ "ok": true }))).into_response()
}

pub async fn post_me_session_link(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let Some(raw_token) = headers
        .get("x-api-token")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return json_err(StatusCode::UNAUTHORIZED, "X-API-Token 헤더가 없습니다");
    };
    if raw_token.len() > 256 {
        return json_err(StatusCode::UNAUTHORIZED, "API 토큰이 올바르지 않습니다");
    }

    let token_hash = sha256_hex(raw_token.as_bytes());
    let Ok(Some(tok)) = state
        .db
        .lookup_api_token(&token_hash, ctx.client_ip.as_deref())
        .await
    else {
        return json_err(StatusCode::UNAUTHORIZED, "API 토큰이 올바르지 않습니다");
    };
    if tok.is_expired {
        return json_err(StatusCode::UNAUTHORIZED, "만료된 API 토큰입니다");
    }

    let Ok(Some(user_auth)) = state.db.find_user_auth_by_id(tok.user_id).await else {
        return json_err(StatusCode::FORBIDDEN, "권한이 없습니다");
    };
    let forced_next = next_forced_step(
        &user_auth.role,
        user_auth.must_change_password,
        user_auth.mfa_enabled,
        user_auth.mfa_recovery_required,
    );
    if user_auth.is_expired
        || forced_next.is_some()
        || !can_open_session_by_token(&user_auth.role, user_auth.mfa_enabled, user_auth.is_active)
    {
        return json_err(StatusCode::FORBIDDEN, "브라우저 세션을 열 수 없는 계정입니다");
    }
    if !scope_has_session_open(&tok.scope) {
        return json_err(StatusCode::FORBIDDEN, "session.open 권한이 없는 토큰입니다");
    }

    let user: UserRow = user_auth.into();
    let recent = state
        .db
        .count_recent_session_links(tok.id)
        .await
        .unwrap_or(0);
    if recent >= 5 {
        let detail = json!({ "token_id": tok.id });
        let _ = state
            .db
            .insert_audit_log(
                &AuditInput {
                    request_id: ctx.request_id,
                    actor_id: Some(user.id),
                    actor_name: Some(&user.username),
                    actor_role: Some(&user.role),
                    action: "session.link",
                    target_type: Some("user"),
                    target_id: Some(user.id),
                    target_name: Some(&user.username),
                    access_level: None,
                    result: "deny",
                    reason: Some("rate_limited"),
                    ip: ctx.client_ip.as_deref(),
                    user_agent: ctx.user_agent.as_deref(),
                    detail: Some(&detail),
                    summary: "세션 링크 발급 분당 횟수 초과",
                },
                &state.config.audit_log_file,
            )
            .await;
        return (
            StatusCode::TOO_MANY_REQUESTS,
            Json(json!({
                "error": "로그인 링크를 너무 자주 요청했습니다 — 잠시 뒤 다시 시도하세요",
                "code": "rate_limited",
                "retry_after": 60,
            })),
        )
            .into_response();
    }

    if !tok.ip_ok {
        let detail = json!({ "token_id": tok.id });
        let _ = state
            .db
            .insert_audit_log(
                &AuditInput {
                    request_id: ctx.request_id,
                    actor_id: Some(user.id),
                    actor_name: Some(&user.username),
                    actor_role: Some(&user.role),
                    action: "session.link",
                    target_type: Some("user"),
                    target_id: Some(user.id),
                    target_name: Some(&user.username),
                    access_level: None,
                    result: "deny",
                    reason: Some("ip_mismatch"),
                    ip: ctx.client_ip.as_deref(),
                    user_agent: ctx.user_agent.as_deref(),
                    detail: Some(&detail),
                    summary: "세션 링크 발급 IP 불일치 거부",
                },
                &state.config.audit_log_file,
            )
            .await;
        return (
            StatusCode::FORBIDDEN,
            Json(json!({
                "error": "이 토큰이 묶인 IP 가 아닌 곳에서 요청했습니다 — 이 PC 를 다시 등록하세요(내 계정 → 프로그램 토큰)",
                "code": "ip_mismatch",
            })),
        )
            .into_response();
    }

    let app_url = state.config.app_url.trim().trim_end_matches('/');
    if !is_valid_app_origin(app_url) {
        return json_err(
            StatusCode::SERVICE_UNAVAILABLE,
            "서버 설정 문제로 로그인 링크를 만들 수 없습니다",
        );
    }

    let Some(ip) = ctx.client_ip.as_deref() else {
        return json_err(StatusCode::BAD_REQUEST, "클라이언트 IP를 확인할 수 없습니다");
    };

    let mut raw_code = [0u8; 32];
    OsRng.fill_bytes(&mut raw_code);
    let code = b64u_encode(&raw_code);
    if !is_valid_session_link_code(&code) {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }
    let code_hash = sha256_hex(code.as_bytes());
    if let Err(e) = state
        .db
        .create_session_link(&code_hash, tok.id, user.id, ip, 30)
        .await
    {
        tracing::error!("create_session_link failed: {e}");
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    let detail = json!({ "token_id": tok.id });
    let _ = state
        .db
        .insert_audit_log(
            &AuditInput {
                request_id: ctx.request_id,
                actor_id: Some(user.id),
                actor_name: Some(&user.username),
                actor_role: Some(&user.role),
                action: "session.link",
                target_type: Some("user"),
                target_id: Some(user.id),
                target_name: Some(&user.username),
                access_level: None,
                result: "allow",
                reason: None,
                ip: Some(ip),
                user_agent: ctx.user_agent.as_deref(),
                detail: Some(&detail),
                summary: "API 토큰 일회용 브라우저 세션 링크 발급",
            },
            &state.config.audit_log_file,
        )
        .await;

    let url = format!("{app_url}/tbox/session/open?code={code}");
    (
        StatusCode::CREATED,
        Json(json!({
            "url": url,
            "expires_in": 30,
        })),
    )
        .into_response()
}

fn is_valid_app_origin(app_url: &str) -> bool {
    let rest = if let Some(s) = app_url.strip_prefix("https://") {
        s
    } else if let Some(s) = app_url.strip_prefix("http://") {
        s
    } else {
        return false;
    };
    if rest.is_empty() {
        return false;
    }
    let (host, port_ok) = match rest.split_once(':') {
        Some((h, p)) => (
            h,
            !p.is_empty() && p.len() <= 5 && p.bytes().all(|b| b.is_ascii_digit()),
        ),
        None => (rest, true),
    };
    port_ok
        && !host.is_empty()
        && host.len() <= 253
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'))
}

fn is_valid_session_link_code(code: &str) -> bool {
    code.len() == 43
        && code
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

fn session_open_return_dest(q: &HashMap<String, String>) -> String {
    match q.get("to").map(|s| s.trim()) {
        Some("/") => "/".to_string(),
        Some(to)
            if to.len() <= 200
                && !to.contains("//")
                && !to.chars().any(|c| c.is_control() || c.is_whitespace())
                && (to.starts_with("/tbox/") || to.starts_with("/community/")) =>
        {
            to.to_string()
        }
        _ => "/tbox/".to_string(),
    }
}

pub async fn get_session_open(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let dest = session_open_return_dest(&q);
    let code = q.get("code").map(String::as_str).unwrap_or("").trim();

    if resolve_session_with_ip(&state, &headers, ctx.client_ip.as_deref())
        .await
        .is_some()
    {
        if is_valid_session_link_code(code) {
            let code_hash = sha256_hex(code.as_bytes());
            if let Ok(Some(link)) = state
                .db
                .find_session_link_by_hash(&code_hash, ctx.client_ip.as_deref())
                .await
            {
                let detail = json!({ "token_id": link.token_id });
                let _ = state
                    .db
                    .insert_audit_log(
                        &AuditInput {
                            request_id: ctx.request_id,
                            actor_id: Some(link.user_id),
                            actor_name: Some(&link.username),
                            actor_role: Some(&link.role),
                            action: "session.open",
                            target_type: Some("user"),
                            target_id: Some(link.user_id),
                            target_name: Some(&link.username),
                            access_level: None,
                            result: "deny",
                            reason: Some("already_logged_in"),
                            ip: ctx.client_ip.as_deref(),
                            user_agent: ctx.user_agent.as_deref(),
                            detail: Some(&detail),
                            summary: "이미 로그인된 브라우저에서 세션 링크 거부",
                        },
                        &state.config.audit_log_file,
                    )
                    .await;
            }
        }
        return redirect_found(&dest);
    }

    if !is_valid_session_link_code(code) {
        return redirect_found("/tbox/login");
    }

    let code_hash = sha256_hex(code.as_bytes());
    let link = match state
        .db
        .find_session_link_by_hash(&code_hash, ctx.client_ip.as_deref())
        .await
    {
        Ok(Some(row)) => row,
        Ok(None) => return redirect_found("/tbox/login"),
        Err(e) => {
            tracing::error!("find_session_link_by_hash failed: {e}");
            return redirect_found("/tbox/login");
        }
    };

    let audit_deny = |reason: &'static str, summary: &'static str| {
        let detail = json!({ "token_id": link.token_id });
        let db = state.db.clone();
        let req_id = ctx.request_id;
        let uid = link.user_id;
        let uname = link.username.clone();
        let ip = ctx.client_ip.clone();
        let ua = ctx.user_agent.clone();
        let audit_file = state.config.audit_log_file.clone();
        async move {
            let _ = db
                .insert_audit_log(
                    &AuditInput {
                        request_id: req_id,
                        actor_id: Some(uid),
                        actor_name: Some(&uname),
                        actor_role: None,
                        action: "session.open",
                        target_type: Some("user"),
                        target_id: Some(uid),
                        target_name: Some(&uname),
                        access_level: None,
                        result: "deny",
                        reason: Some(reason),
                        ip: ip.as_deref(),
                        user_agent: ua.as_deref(),
                        detail: Some(&detail),
                        summary,
                    },
                    &audit_file,
                )
                .await;
        }
    };

    if link.is_used {
        audit_deny("link_used", "이미 사용된 세션 링크 거부").await;
        return redirect_found("/tbox/login");
    }
    if link.is_expired {
        audit_deny("link_expired", "만료된 세션 링크 거부").await;
        return redirect_found("/tbox/login");
    }
    if !link.token_ok {
        audit_deny("token_invalid", "유효하지 않은 토큰 세션 링크 거부").await;
        return redirect_found("/tbox/login");
    }
    if !link.ip_ok {
        audit_deny("ip_mismatch", "세션 링크 IP 불일치 거부").await;
        return redirect_found("/tbox/login");
    }

    let forced_next = next_forced_step(
        &link.role,
        link.must_change_password,
        link.mfa_enabled,
        link.mfa_recovery_required,
    );
    if !link.is_active
        || link.user_expired
        || forced_next.is_some()
        || !can_open_session_by_token(&link.role, link.mfa_enabled, link.is_active)
    {
        audit_deny("user_disabled", "브라우저 세션 개설 불가 계정 거부").await;
        return redirect_found("/tbox/login");
    }

    let mut raw_sess = [0u8; 32];
    OsRng.fill_bytes(&mut raw_sess);
    let raw_sess_hex = hex::encode(raw_sess);
    let sess_hash = sha256_hex(raw_sess_hex.as_bytes());

    let token_max_hours = state
        .config
        .session_max_hours
        .clamp(1, TOKEN_SESSION_MAX_HOURS);
    match state
        .db
        .consume_session_link_and_create_session(
            link.id,
            link.user_id,
            link.token_id,
            &sess_hash,
            token_max_hours,
            ctx.client_ip.as_deref(),
            ctx.user_agent.as_deref(),
        )
        .await
    {
        Ok(true) => {
            let detail = json!({
                "token_id": link.token_id,
                "link_ip": link.link_ip,
            });
            let _ = state
                .db
                .insert_audit_log(
                    &AuditInput {
                        request_id: ctx.request_id,
                        actor_id: Some(link.user_id),
                        actor_name: Some(&link.username),
                        actor_role: Some(&link.role),
                        action: "session.open",
                        target_type: Some("user"),
                        target_id: Some(link.user_id),
                        target_name: Some(&link.username),
                        access_level: None,
                        result: "allow",
                        reason: None,
                        ip: ctx.client_ip.as_deref(),
                        user_agent: ctx.user_agent.as_deref(),
                        detail: Some(&detail),
                        summary: "API 토큰 세션 링크로 브라우저 로그인",
                    },
                    &state.config.audit_log_file,
                )
                .await;
            let mut res = redirect_found(&dest);
            append_session_cookies(res.headers_mut(), &raw_sess_hex, state.config.is_https(), None);
            res
        }
        Ok(false) => {
            audit_deny("link_used", "경합으로 이미 사용된 세션 링크 거부").await;
            redirect_found("/tbox/login")
        }
        Err(e) => {
            tracing::error!("consume_session_link_and_create_session failed: {e}");
            redirect_found("/tbox/login")
        }
    }
}

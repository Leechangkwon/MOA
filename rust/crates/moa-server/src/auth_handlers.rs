use axum::extract::{Extension, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use chrono::{Duration, Utc};
use moa_core::authz::{
    can_admin, can_fetch, can_manage_org, can_manage_users, can_view_audit, next_forced_step,
    token_scopes_for, uploadable_levels, PermissionSpec, ROLE_ADMIN, ROLE_GUEST,
};
use moa_core::security::{
    csrf_token, effective_session_max_hours, hash_argon2id_password, random_hex_token,
    session_cookie_max_age_secs, sha256_hex, validate_new_password, validate_username,
    verify_argon2id_or_dummy, verify_argon2id_password, MAX_PASSWORD_BYTES, TEMP_PASSWORD_HOURS,
};
use moa_core::totp;
use moa_db::audit::AuditInput;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

use crate::middleware::{
    append_clear_session_cookies, append_session_cookies, check_forced_gate, resolve_session,
    resolve_session_with_ip, verify_csrf_header, RequestContext,
};
use crate::router::AppState;

#[derive(Deserialize)]
pub struct LoginRequest {
    pub username: String,
    pub password: String,
    #[serde(default)]
    pub otp: Option<String>,
    #[serde(default)]
    pub remember: bool,
}

#[derive(Deserialize)]
pub struct PasswordChangeRequest {
    #[serde(alias = "current")]
    pub current_password: String,
    #[serde(alias = "new")]
    pub new_password: String,
}

#[derive(Deserialize)]
pub struct MfaConfirmRequest {
    #[serde(alias = "otp")]
    pub code: String,
}

#[derive(Deserialize)]
pub struct MfaDisableRequest {
    #[serde(alias = "current_password")]
    pub password: String,
    #[serde(alias = "otp")]
    pub code: String,
}

#[derive(Deserialize)]
pub struct SettingsPatchRequest {
    pub high_contrast: bool,
}

#[derive(Serialize)]
struct ErrorJson<'a> {
    error: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    mfa_required: Option<bool>,
}

#[derive(Serialize)]
pub struct UserPublic {
    pub id: i64,
    pub username: String,
    pub display_name: Option<String>,
    pub role: String,
    pub mfa_enabled: bool,
    pub high_contrast: bool,
    pub can_admin: bool,
    pub can_manage_users: bool,
    pub can_manage_org: bool,
    pub can_view_audit: bool,
}

fn user_public(u: &moa_db::models::UserRow) -> UserPublic {
    UserPublic {
        id: u.id,
        username: u.username.clone(),
        display_name: u.display_name.clone(),
        role: u.role.clone(),
        mfa_enabled: u.mfa_enabled,
        high_contrast: u.high_contrast,
        can_admin: can_admin(&u.role),
        can_manage_users: can_manage_users(&u.role),
        can_manage_org: can_manage_org(&u.role),
        can_view_audit: can_view_audit(&u.role),
    }
}

fn json_err(status: StatusCode, msg: &'static str) -> Response {
    (
        status,
        Json(ErrorJson {
            error: msg,
            mfa_required: None,
        }),
    )
        .into_response()
}

pub async fn post_login(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Json(payload): Json<LoginRequest>,
) -> Response {
    let username = payload.username.trim().to_string();
    let password = payload.password;
    let otp = payload.otp.as_deref().map(str::trim).unwrap_or("");

    if !validate_username(&username) || password.is_empty() || password.len() > MAX_PASSWORD_BYTES {
        let _ = verify_argon2id_or_dummy("invalid", None);
        let _ = state
            .db
            .insert_audit_log(
                &AuditInput {
                    request_id: ctx.request_id,
                    actor_id: None,
                    actor_name: Some(&username),
                    actor_role: None,
                    action: "auth.login",
                    target_type: Some("user"),
                    target_id: None,
                    target_name: Some(&username),
                    access_level: None,
                    result: "deny",
                    reason: Some("invalid_input"),
                    ip: ctx.client_ip.as_deref(),
                    user_agent: ctx.user_agent.as_deref(),
                    detail: None,
                    summary: "로그인 거부 (잘못된 입력 형식)",
                },
                &state.config.audit_log_file,
            )
            .await;
        return json_err(StatusCode::UNAUTHORIZED, "아이디 또는 비밀번호가 올바르지 않습니다");
    }

    let user = match state.db.find_user_by_username(&username).await {
        Ok(Some(u)) => u,
        Ok(None) => {
            let _ = verify_argon2id_or_dummy(&password, None);
            let _ = state
                .db
                .insert_audit_log(
                    &AuditInput {
                        request_id: ctx.request_id,
                        actor_id: None,
                        actor_name: Some(&username),
                        actor_role: None,
                        action: "auth.login",
                        target_type: Some("user"),
                        target_id: None,
                        target_name: Some(&username),
                        access_level: None,
                        result: "deny",
                        reason: Some("invalid_credentials"),
                        ip: ctx.client_ip.as_deref(),
                        user_agent: ctx.user_agent.as_deref(),
                        detail: None,
                        summary: "로그인 실패 (아이디 또는 비밀번호 불일치)",
                    },
                    &state.config.audit_log_file,
                )
                .await;
            return json_err(StatusCode::UNAUTHORIZED, "아이디 또는 비밀번호가 올바르지 않습니다");
        }
        Err(err) => {
            tracing::error!(request_id = %ctx.request_id, error = %err, "login lookup failed");
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
        }
    };

    if let Some(locked_until) = user.locked_until {
        if locked_until > Utc::now() {
            let _ = state
                .db
                .insert_audit_log(
                    &AuditInput {
                        request_id: ctx.request_id,
                        actor_id: Some(user.id),
                        actor_name: Some(&user.username),
                        actor_role: Some(&user.role),
                        action: "auth.login",
                        target_type: Some("user"),
                        target_id: Some(user.id),
                        target_name: Some(&user.username),
                        access_level: None,
                        result: "deny",
                        reason: Some("account_locked"),
                        ip: ctx.client_ip.as_deref(),
                        user_agent: ctx.user_agent.as_deref(),
                        detail: None,
                        summary: "로그인 거부 (계정 일시 잠금)",
                    },
                    &state.config.audit_log_file,
                )
                .await;
            return json_err(
                StatusCode::LOCKED,
                "로그인 시도가 많아 계정이 잠시 잠겼습니다. 10분 뒤 다시 시도하세요",
            );
        }
    }

    let is_expired = user.expires_at.is_some_and(|exp| exp <= Utc::now());
    if !user.is_active || is_expired {
        let _ = verify_argon2id_or_dummy(&password, None);
        let _ = state
            .db
            .insert_audit_log(
                &AuditInput {
                    request_id: ctx.request_id,
                    actor_id: Some(user.id),
                    actor_name: Some(&user.username),
                    actor_role: Some(&user.role),
                    action: "auth.login",
                    target_type: Some("user"),
                    target_id: Some(user.id),
                    target_name: Some(&user.username),
                    access_level: None,
                    result: "deny",
                    reason: Some("inactive_or_expired"),
                    ip: ctx.client_ip.as_deref(),
                    user_agent: ctx.user_agent.as_deref(),
                    detail: None,
                    summary: "로그인 거부 (비활성 또는 만료된 계정)",
                },
                &state.config.audit_log_file,
            )
            .await;
        return json_err(StatusCode::UNAUTHORIZED, "아이디 또는 비밀번호가 올바르지 않습니다");
    }

    if !verify_argon2id_password(&password, &user.password_hash) {
        let _ = state.db.record_failed_login(user.id).await;
        let _ = state
            .db
            .insert_audit_log(
                &AuditInput {
                    request_id: ctx.request_id,
                    actor_id: Some(user.id),
                    actor_name: Some(&user.username),
                    actor_role: Some(&user.role),
                    action: "auth.login",
                    target_type: Some("user"),
                    target_id: Some(user.id),
                    target_name: Some(&user.username),
                    access_level: None,
                    result: "deny",
                    reason: Some("bad_password"),
                    ip: ctx.client_ip.as_deref(),
                    user_agent: ctx.user_agent.as_deref(),
                    detail: None,
                    summary: "로그인 실패 (비밀번호 불일치)",
                },
                &state.config.audit_log_file,
            )
            .await;
        return json_err(StatusCode::UNAUTHORIZED, "아이디 또는 비밀번호가 올바르지 않습니다");
    }

    if user.must_change_password
        && user
            .temp_password_issued_at
            .is_some_and(|issued| issued + Duration::hours(TEMP_PASSWORD_HOURS) < Utc::now())
    {
        let _ = state
            .db
            .insert_audit_log(
                &AuditInput {
                    request_id: ctx.request_id,
                    actor_id: Some(user.id),
                    actor_name: Some(&user.username),
                    actor_role: Some(&user.role),
                    action: "auth.login",
                    target_type: Some("user"),
                    target_id: Some(user.id),
                    target_name: Some(&user.username),
                    access_level: None,
                    result: "deny",
                    reason: Some("temp_expired"),
                    ip: ctx.client_ip.as_deref(),
                    user_agent: ctx.user_agent.as_deref(),
                    detail: None,
                    summary: "로그인 거부 (만료된 임시 비밀번호)",
                },
                &state.config.audit_log_file,
            )
            .await;
        return json_err(
            StatusCode::UNAUTHORIZED,
            "임시 비밀번호가 만료되었습니다(발급 뒤 72시간). 관리자에게 다시 발급을 요청하세요",
        );
    }

    let mut matched_mfa_step: Option<i64> = None;
    if user.mfa_enabled {
        if otp.is_empty() {
            return (
                StatusCode::UNAUTHORIZED,
                Json(ErrorJson {
                    error: "2단계 인증 코드를 입력해 주세요",
                    mfa_required: Some(true),
                }),
            )
                .into_response();
        }
        let Some(secret) = user.mfa_secret.as_deref() else {
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
        };
        let now = Utc::now().timestamp();
        let step = totp::verify_step(secret, otp, 0, now);
        let reused = step.is_some_and(|s| user.mfa_last_step.is_some_and(|last| s <= last));
        if step.is_none() || reused {
            let _ = state.db.record_failed_login(user.id).await;
            let _ = state
                .db
                .insert_audit_log(
                    &AuditInput {
                        request_id: ctx.request_id,
                        actor_id: Some(user.id),
                        actor_name: Some(&user.username),
                        actor_role: Some(&user.role),
                        action: "auth.login",
                        target_type: Some("user"),
                        target_id: Some(user.id),
                        target_name: Some(&user.username),
                        access_level: None,
                        result: "deny",
                        reason: Some(if reused { "mfa_code_reused" } else { "bad_mfa_code" }),
                        ip: ctx.client_ip.as_deref(),
                        user_agent: ctx.user_agent.as_deref(),
                        detail: None,
                        summary: "로그인 실패 (2단계 인증 코드 오류)",
                    },
                    &state.config.audit_log_file,
                )
                .await;
            return json_err(StatusCode::UNAUTHORIZED, "인증 코드가 올바르지 않거나 이미 사용되었습니다");
        }
        matched_mfa_step = step;
    }

    if let Err(err) = state.db.record_login_success(user.id, matched_mfa_step).await {
        tracing::error!(request_id = %ctx.request_id, error = %err, "record_login_success failed");
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    let max_hours = effective_session_max_hours(&user.role, state.config.session_max_hours);
    let cookie_max_age = session_cookie_max_age_secs(&user.role, payload.remember, max_hours);

    let raw_token = random_hex_token(32);
    let session_hash = sha256_hex(raw_token.as_bytes());
    if let Err(err) = state
        .db
        .create_session(
            &session_hash,
            user.id,
            max_hours,
            ctx.client_ip.as_deref(),
            ctx.user_agent.as_deref(),
        )
        .await
    {
        tracing::error!(request_id = %ctx.request_id, error = %err, "create_session failed");
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    let _ = state
        .db
        .insert_audit_log(
            &AuditInput {
                request_id: ctx.request_id,
                actor_id: Some(user.id),
                actor_name: Some(&user.username),
                actor_role: Some(&user.role),
                action: "auth.login",
                target_type: Some("user"),
                target_id: Some(user.id),
                target_name: Some(&user.username),
                access_level: None,
                result: "allow",
                reason: None,
                ip: ctx.client_ip.as_deref(),
                user_agent: ctx.user_agent.as_deref(),
                detail: None,
                summary: "로그인 성공",
            },
            &state.config.audit_log_file,
        )
        .await;

    let csrf = csrf_token(&session_hash, &state.config.app_secret);
    let next_step = next_forced_step(
        &user.role,
        user.must_change_password,
        user.mfa_enabled,
        user.mfa_recovery_required,
    );
    let mut res = (
        StatusCode::OK,
        Json(serde_json::json!({
            "ok": true,
            "user": user_public(&user),
            "csrf_token": csrf,
            "next": next_step,
        })),
    )
        .into_response();
    append_session_cookies(
        res.headers_mut(),
        &raw_token,
        state.config.is_https(),
        cookie_max_age,
    );
    res
}

pub async fn post_logout(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let Some(sess) = resolve_session(&state, &headers).await else {
        return json_err(StatusCode::UNAUTHORIZED, "로그인이 필요합니다");
    };
    if !verify_csrf_header(&headers, &sess.session_id, &state.config.app_secret) {
        return json_err(StatusCode::FORBIDDEN, "요청 검증에 실패했습니다");
    }

    let _ = state.db.delete_session(&sess.session_id).await;
    let _ = state
        .db
        .insert_audit_log(
            &AuditInput {
                request_id: ctx.request_id,
                actor_id: Some(sess.user.id),
                actor_name: Some(&sess.user.username),
                actor_role: Some(&sess.user.role),
                action: "auth.logout",
                target_type: Some("user"),
                target_id: Some(sess.user.id),
                target_name: Some(&sess.user.username),
                access_level: None,
                result: "allow",
                reason: None,
                ip: ctx.client_ip.as_deref(),
                user_agent: ctx.user_agent.as_deref(),
                detail: None,
                summary: "로그아웃",
            },
            &state.config.audit_log_file,
        )
        .await;

    let mut res = (StatusCode::OK, Json(serde_json::json!({ "ok": true }))).into_response();
    append_clear_session_cookies(res.headers_mut(), state.config.is_https());
    res
}

pub async fn get_me(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let Some(sess) = resolve_session_with_ip(&state, &headers, ctx.client_ip.as_deref()).await else {
        return json_err(StatusCode::UNAUTHORIZED, "로그인이 필요합니다");
    };
    me_json(&state, &sess).await
}

pub(crate) async fn me_json(state: &AppState, sess: &moa_db::auth::SessionUser) -> Response {
    let csrf = csrf_token(&sess.session_id, &state.config.app_secret);
    let perms = state
        .db
        .list_permissions(&sess.user.role)
        .await
        .unwrap_or_default();
    let perm_specs: Vec<PermissionSpec> = perms
        .iter()
        .map(|p| PermissionSpec {
            access_level: p.access_level.clone(),
            can_read: p.can_read,
            can_upload: p.can_upload,
        })
        .collect();

    let next_step = next_forced_step(
        &sess.real_role,
        sess.user.must_change_password,
        sess.user.mfa_enabled,
        sess.user.mfa_recovery_required,
    );

    let team_name = match sess.user.team_id {
        Some(tid) => state.db.get_team_name(tid).await.ok().flatten(),
        None => None,
    };

    let upload_levels = uploadable_levels(&perm_specs);
    let can_fetch_flag = can_fetch(&sess.user.role);
    let mut public_hosts = match moa_core::fetch_guard::parse_env_allowed_hosts(
        state.config.fetch_allowed_hosts.as_deref().unwrap_or(""),
    ) {
        Ok(env_hosts) => {
            let mut db_hosts = state
                .db
                .list_active_fetch_host_names()
                .await
                .unwrap_or_default();
            for h in env_hosts {
                if !db_hosts.contains(&h) {
                    db_hosts.push(h);
                }
            }
            db_hosts.sort();
            db_hosts
        }
        Err(_) => Vec::new(),
    };
    public_hosts.dedup();
    let fetch_enabled = !public_hosts.is_empty();
    let token_scopes = token_scopes_for(&perm_specs, sess.user.mfa_enabled);
    let can_community_write = sess.user.role != ROLE_GUEST && !upload_levels.is_empty();
    let mfa_required = sess.real_role == ROLE_ADMIN;
    let mfa_recommended = !mfa_required && !sess.user.mfa_enabled && sess.real_role != ROLE_GUEST;
    let access_requests_pending = state
        .db
        .count_pending_access_requests_for_host(sess.user.id, can_admin(&sess.user.role))
        .await
        .unwrap_or(0);
    let passkeys_active = state
        .db
        .count_active_passkeys(sess.user.id)
        .await
        .unwrap_or(0);
    let passkey_available = moa_core::webauthn::config_from(&state.config.app_url).is_some()
        && state.db.passkey_tables_ready().await;

    let acting_as = if sess.acting {
        Some(serde_json::json!({
            "role": sess.user.role,
            "team_name": team_name,
        }))
    } else {
        None
    };

    let mut body = serde_json::json!({
        "user": user_public(&sess.user),
        "permissions": perms,
        "member_id": sess.user.id,
        "username": sess.user.username,
        "display_name": sess.user.display_name,
        "role": sess.user.role,
        "team_id": sess.user.team_id,
        "team_name": team_name,
        "csrf_token": csrf,
        "upload_levels": upload_levels,
        "can_fetch": can_fetch_flag,
        "fetch_enabled": fetch_enabled,
        "can_view_audit": can_view_audit(&sess.user.role),
        "can_manage_users": can_manage_users(&sess.user.role),
        "can_view_trash": can_manage_users(&sess.user.role),
        "can_manage_org": can_manage_org(&sess.user.role),
        "can_view_wiki": can_admin(&sess.user.role),
        "can_admin": can_admin(&sess.user.role),
        "can_community_write": can_community_write,
        "mfa_enabled": sess.user.mfa_enabled,
        "high_contrast": sess.user.high_contrast,
        "token_scopes": token_scopes,
        "can_issue_tokens": sess.user.mfa_enabled,
        "next": next_step,
        "must_change_password": sess.user.must_change_password,
        "mfa_setup_required": sess.user.mfa_setup_required,
        "mfa_required": mfa_required,
        "mfa_recovery_required": sess.user.mfa_recovery_required,
        "mfa_recommended": mfa_recommended,
        "reauth_fresh": sess.reauth_fresh,
        "access_requests_pending": access_requests_pending,
        "acting": sess.acting,
        "acting_as": acting_as,
        "real_role": sess.real_role,
        "acting_idle_minutes": 30,
        "can_stop_acting": sess.acting,
        "passkey_available": passkey_available,
        "passkeys_active": passkeys_active,
    });

    if can_fetch_flag {
        if let Some(obj) = body.as_object_mut() {
            obj.insert(
                "fetch_hosts_public".to_string(),
                serde_json::json!(public_hosts),
            );
        }
    }

    (StatusCode::OK, Json(body)).into_response()
}

async fn record_self_auth_audit(
    state: &AppState,
    ctx: &RequestContext,
    sess: &moa_db::auth::SessionUser,
    action: &str,
    result: &str,
    reason: Option<&str>,
    detail: Option<&serde_json::Value>,
    summary: &str,
) {
    let _ = state
        .db
        .insert_audit_log(
            &AuditInput {
                request_id: ctx.request_id,
                actor_id: Some(sess.user.id),
                actor_name: Some(&sess.user.username),
                actor_role: Some(&sess.user.role),
                action,
                target_type: Some("user"),
                target_id: Some(sess.user.id),
                target_name: Some(&sess.user.username),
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

pub async fn post_change_password(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Json(payload): Json<PasswordChangeRequest>,
) -> Response {
    let Some(sess) = resolve_session(&state, &headers).await else {
        return json_err(StatusCode::UNAUTHORIZED, "로그인이 필요합니다");
    };
    if !verify_csrf_header(&headers, &sess.session_id, &state.config.app_secret) {
        return json_err(StatusCode::FORBIDDEN, "요청 검증에 실패했습니다");
    }

    if !verify_argon2id_password(&payload.current_password, &sess.user.password_hash) {
        let _ = state.db.record_failed_login(sess.user.id).await;
        record_self_auth_audit(
            &state,
            &ctx,
            &sess,
            "auth.password_change",
            "deny",
            Some("bad_password"),
            None,
            "비밀번호 변경 실패",
        )
        .await;
        return json_err(StatusCode::BAD_REQUEST, "잘못된 요청입니다");
    }
    if let Err(err) = validate_new_password(&payload.new_password) {
        return (
            StatusCode::BAD_REQUEST,
            Json(ErrorJson {
                error: err.public_message(),
                mfa_required: None,
            }),
        )
            .into_response();
    }
    if payload.new_password == payload.current_password {
        return json_err(StatusCode::BAD_REQUEST, "새 비밀번호는 현재 비밀번호와 달라야 합니다");
    }

    let new_hash = match hash_argon2id_password(&payload.new_password) {
        Ok(h) => h,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };
    let Ok((tokens_revoked, passkeys_revoked)) =
        state.db.update_password(sess.user.id, &new_hash).await
    else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    };
    let sessions_revoked = state
        .db
        .delete_other_user_sessions(sess.user.id, &sess.session_id)
        .await
        .unwrap_or(0);
    let detail = serde_json::json!({
        "sessions_revoked": sessions_revoked,
        "tokens_revoked": tokens_revoked,
        "passkeys_revoked": passkeys_revoked,
        "forced": sess.user.must_change_password,
    });
    record_self_auth_audit(
        &state,
        &ctx,
        &sess,
        "auth.password_change",
        "allow",
        None,
        Some(&detail),
        "비밀번호 변경",
    )
    .await;

    (
        StatusCode::OK,
        Json(serde_json::json!({
            "ok": true,
            "sessions_revoked": sessions_revoked,
            "tokens_revoked": tokens_revoked,
            "passkeys_revoked": passkeys_revoked,
        })),
    )
        .into_response()
}

pub async fn post_mfa_enroll(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let Some(sess) = resolve_session(&state, &headers).await else {
        return json_err(StatusCode::UNAUTHORIZED, "로그인이 필요합니다");
    };
    if !verify_csrf_header(&headers, &sess.session_id, &state.config.app_secret) {
        return json_err(StatusCode::FORBIDDEN, "요청 검증에 실패했습니다");
    }
    if let Some(blocked) =
        check_forced_gate(&state, &ctx, &sess, "POST /api/me/mfa/enroll", false, true).await
    {
        return blocked;
    }
    if sess.user.mfa_enabled {
        return json_err(StatusCode::BAD_REQUEST, "이미 2단계 인증이 켜져 있습니다");
    }

    let secret = totp::generate_secret();
    if state
        .db
        .set_mfa_secret_pending(sess.user.id, &secret)
        .await
        .is_err()
    {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }
    let uri = totp::otpauth_uri(&sess.user.username, &secret);
    let Ok(qr) = totp::qr_matrix(&uri) else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "QR 코드 생성에 실패했습니다");
    };
    (
        StatusCode::OK,
        Json(serde_json::json!({
            "secret": secret,
            "otpauth": uri,
            "digits": totp::TOTP_DIGITS,
            "period": totp::TOTP_PERIOD,
            "qr": qr,
        })),
    )
        .into_response()
}

pub async fn post_mfa_confirm(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Json(payload): Json<MfaConfirmRequest>,
) -> Response {
    let Some(sess) = resolve_session(&state, &headers).await else {
        return json_err(StatusCode::UNAUTHORIZED, "로그인이 필요합니다");
    };
    if !verify_csrf_header(&headers, &sess.session_id, &state.config.app_secret) {
        return json_err(StatusCode::FORBIDDEN, "요청 검증에 실패했습니다");
    }
    if let Some(blocked) =
        check_forced_gate(&state, &ctx, &sess, "POST /api/me/mfa/confirm", false, true).await
    {
        return blocked;
    }
    let Some(secret) = sess.user.mfa_secret.as_deref() else {
        return json_err(StatusCode::BAD_REQUEST, "먼저 2단계 인증 비밀키를 발급하세요");
    };
    let code = payload.code.trim();
    let Some(step) = totp::verify_step(secret, code, 0, Utc::now().timestamp()) else {
        let _ = state.db.record_failed_login(sess.user.id).await;
        record_self_auth_audit(
            &state,
            &ctx,
            &sess,
            "user.mfa_enable",
            "deny",
            Some("bad_otp"),
            None,
            "2단계 인증(TOTP) 활성화 실패",
        )
        .await;
        return json_err(StatusCode::BAD_REQUEST, "잘못된 요청입니다");
    };
    if state.db.enable_mfa(sess.user.id, step).await.is_err() {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }
    record_self_auth_audit(
        &state,
        &ctx,
        &sess,
        "user.mfa_enable",
        "allow",
        None,
        None,
        "2단계 인증(TOTP) 활성화",
    )
    .await;

    (
        StatusCode::OK,
        Json(serde_json::json!({ "ok": true, "mfa_enabled": true })),
    )
        .into_response()
}

pub async fn post_mfa_disable(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Json(payload): Json<MfaDisableRequest>,
) -> Response {
    let Some(sess) = resolve_session(&state, &headers).await else {
        return json_err(StatusCode::UNAUTHORIZED, "로그인이 필요합니다");
    };
    if !verify_csrf_header(&headers, &sess.session_id, &state.config.app_secret) {
        return json_err(StatusCode::FORBIDDEN, "요청 검증에 실패했습니다");
    }
    if let Some(blocked) =
        check_forced_gate(&state, &ctx, &sess, "POST /api/me/mfa/disable", false, false).await
    {
        return blocked;
    }
    if !sess.user.mfa_enabled {
        return json_err(StatusCode::BAD_REQUEST, "잘못된 요청입니다");
    }
    let Some(secret) = sess.user.mfa_secret.as_deref() else {
        return json_err(StatusCode::BAD_REQUEST, "잘못된 요청입니다");
    };
    if !verify_argon2id_password(&payload.password, &sess.user.password_hash) {
        let _ = state.db.record_failed_login(sess.user.id).await;
        record_self_auth_audit(
            &state,
            &ctx,
            &sess,
            "user.mfa_disable",
            "deny",
            Some("bad_password"),
            None,
            "2단계 인증(TOTP) 해제 실패",
        )
        .await;
        return json_err(StatusCode::BAD_REQUEST, "잘못된 요청입니다");
    }
    let Some(step) = totp::verify_step(secret, payload.code.trim(), 0, Utc::now().timestamp()) else {
        let _ = state.db.record_failed_login(sess.user.id).await;
        record_self_auth_audit(
            &state,
            &ctx,
            &sess,
            "user.mfa_disable",
            "deny",
            Some("bad_otp"),
            None,
            "2단계 인증(TOTP) 해제 실패",
        )
        .await;
        return json_err(StatusCode::BAD_REQUEST, "잘못된 요청입니다");
    };
    if sess.user.mfa_last_step.is_some_and(|last| step <= last) {
        let _ = state.db.record_failed_login(sess.user.id).await;
        record_self_auth_audit(
            &state,
            &ctx,
            &sess,
            "user.mfa_disable",
            "deny",
            Some("otp_replay"),
            None,
            "2단계 인증(TOTP) 해제 실패",
        )
        .await;
        return json_err(StatusCode::BAD_REQUEST, "잘못된 요청입니다");
    }
    if state.db.disable_mfa(sess.user.id).await.is_err() {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }
    record_self_auth_audit(
        &state,
        &ctx,
        &sess,
        "user.mfa_disable",
        "allow",
        None,
        None,
        "2단계 인증(TOTP) 해제",
    )
    .await;

    (
        StatusCode::OK,
        Json(serde_json::json!({ "ok": true, "mfa_enabled": false })),
    )
        .into_response()
}

pub async fn patch_me_settings(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Json(payload): Json<SettingsPatchRequest>,
) -> Response {
    let sess = match crate::middleware::require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "PATCH /api/me/settings",
        true,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    if state
        .db
        .update_high_contrast(sess.user.id, payload.high_contrast)
        .await
        .is_err()
    {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }
    (
        StatusCode::OK,
        Json(serde_json::json!({ "ok": true, "high_contrast": payload.high_contrast })),
    )
        .into_response()
}

pub async fn get_activity(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let sess = match crate::middleware::require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "GET /api/me/activity",
        false,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    let page = q
        .get("page")
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(1)
        .max(1);
    let per_page = 20;
    match state.db.list_my_activity(sess.user.id, page, per_page).await {
        Ok((items, total)) => (
            StatusCode::OK,
            Json(serde_json::json!({
                "items": items,
                "page": page,
                "per_page": per_page,
                "total": total,
            })),
        )
            .into_response(),
        Err(_) => json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActStartRequest {
    pub role: String,
    #[serde(default)]
    pub team_id: Option<serde_json::Value>,
}

pub async fn post_act_start(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Json(payload): Json<ActStartRequest>,
) -> Response {
    let sess = match crate::middleware::require_admin_sudo(
        &state,
        &ctx,
        &headers,
        "role:Admin",
        "POST /api/me/act",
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

    if sess.real_role != "Admin" || sess.acting {
        return json_err(StatusCode::FORBIDDEN, "권한이 없습니다");
    }
    if !moa_core::authz::is_acting_assignable_role(&payload.role) {
        return json_err(StatusCode::BAD_REQUEST, "잘못된 요청입니다");
    }

    let act_team = match payload.team_id {
        None | Some(serde_json::Value::Null) => None,
        Some(serde_json::Value::String(ref s)) if s.is_empty() => None,
        Some(serde_json::Value::Number(n)) => {
            let Some(tid) = n.as_i64().filter(|id| *id > 0) else {
                return json_err(StatusCode::BAD_REQUEST, "잘못된 요청입니다");
            };
            if !state.db.active_team_exists(tid).await.unwrap_or(false) {
                return json_err(StatusCode::BAD_REQUEST, "잘못된 요청입니다");
            }
            Some(tid)
        }
        Some(serde_json::Value::String(ref s)) => {
            let Ok(tid) = s.parse::<i64>().map_err(|_| ()) else {
                return json_err(StatusCode::BAD_REQUEST, "잘못된 요청입니다");
            };
            if tid <= 0 || !state.db.active_team_exists(tid).await.unwrap_or(false) {
                return json_err(StatusCode::BAD_REQUEST, "잘못된 요청입니다");
            }
            Some(tid)
        }
        _ => return json_err(StatusCode::BAD_REQUEST, "잘못된 요청입니다"),
    };

    if state
        .db
        .set_acting_as(&sess.session_id, &payload.role, act_team)
        .await
        .is_err()
    {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    let detail = serde_json::json!({
        "role": payload.role,
        "team_id": act_team,
        "idle_minutes": 30,
    });
    let _ = state
        .db
        .insert_audit_log(
            &AuditInput {
                request_id: ctx.request_id,
                actor_id: Some(sess.user.id),
                actor_name: Some(&sess.user.username),
                actor_role: Some(&sess.real_role),
                action: "act.start",
                target_type: Some("user"),
                target_id: Some(sess.user.id),
                target_name: Some(&sess.user.username),
                access_level: None,
                result: "allow",
                reason: None,
                ip: ctx.client_ip.as_deref(),
                user_agent: ctx.user_agent.as_deref(),
                detail: Some(&detail),
                summary: "역할로 보기 시작",
            },
            &state.config.audit_log_file,
        )
        .await;

    let Some(reloaded) =
        resolve_session_with_ip(&state, &headers, ctx.client_ip.as_deref()).await
    else {
        return json_err(StatusCode::UNAUTHORIZED, "로그인이 필요합니다");
    };
    me_json(&state, &reloaded).await
}

pub async fn delete_act_stop(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let sess = match crate::middleware::require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "DELETE /api/me/act",
        true,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };

    if sess.acting {
        if state.db.clear_acting_as(&sess.session_id).await.is_err() {
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
        }
        let _ = state
            .db
            .insert_audit_log(
                &AuditInput {
                    request_id: ctx.request_id,
                    actor_id: Some(sess.user.id),
                    actor_name: Some(&sess.user.username),
                    actor_role: Some(&sess.real_role),
                    action: "act.stop",
                    target_type: Some("user"),
                    target_id: Some(sess.user.id),
                    target_name: Some(&sess.user.username),
                    access_level: None,
                    result: "allow",
                    reason: None,
                    ip: ctx.client_ip.as_deref(),
                    user_agent: ctx.user_agent.as_deref(),
                    detail: None,
                    summary: "역할로 보기 종료",
                },
                &state.config.audit_log_file,
            )
            .await;
    }

    let Some(reloaded) =
        resolve_session_with_ip(&state, &headers, ctx.client_ip.as_deref()).await
    else {
        return json_err(StatusCode::UNAUTHORIZED, "로그인이 필요합니다");
    };
    me_json(&state, &reloaded).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_js_mfa_and_password_payloads_deserialize() {
        let disable: MfaDisableRequest = serde_json::from_str(
            r#"{"current_password":"pw1","otp":"123456"}"#,
        )
        .expect("app.js mfa disable payload");
        assert_eq!(disable.password, "pw1");
        assert_eq!(disable.code, "123456");

        let confirm: MfaConfirmRequest =
            serde_json::from_str(r#"{"otp":"654321"}"#).expect("app.js mfa confirm payload");
        assert_eq!(confirm.code, "654321");

        let pw: PasswordChangeRequest = serde_json::from_str(
            r#"{"current":"oldpw12345","new":"newpw123456"}"#,
        )
        .expect("app.js password change payload");
        assert_eq!(pw.current_password, "oldpw12345");
        assert_eq!(pw.new_password, "newpw123456");
    }
}

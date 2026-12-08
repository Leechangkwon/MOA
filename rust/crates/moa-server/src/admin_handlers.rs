use std::collections::{HashMap, HashSet};

use axum::extract::{Extension, Path as AxumPath, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use chrono::{DateTime, FixedOffset, NaiveDate, NaiveDateTime, TimeZone, Utc};
use moa_core::authz::{
    allows_team, is_valid_role, locked_permission_cell, requires_expiry,
    validate_permission_matrix_changes, PermissionCellChange, ROLE_ADMIN,
};
use moa_core::security::{
    clean_display_name, generate_temp_password, hash_argon2id_password, is_deleted_prefix,
    is_review_account, validate_reason_text, validate_team_name, validate_username,
    verify_argon2id_password, MAX_PASSWORD_BYTES, REAUTH_MINUTES,
};
use moa_core::totp;
use moa_db::admin::AuditQueryFilters;
use moa_db::audit::AuditInput;
use moa_db::models::UserRow;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use crate::middleware::{
    check_consent_gate, check_forced_gate, parse_design_prefs, redirect_found,
    require_admin_sudo, require_gated_api_session, resolve_session,
    sidebar_collapsed_from_headers, RequestContext,
};
use crate::router::{no_store_html, to_page_user, AppState};
use moa_web::{canon_pages, shell::ShellOptions};

#[derive(Serialize)]
struct ErrJson<'a> {
    error: &'a str,
}

fn json_err(status: StatusCode, msg: &'static str) -> Response {
    (status, Json(ErrJson { error: msg })).into_response()
}

fn allowlist_reauth_to(raw: Option<&str>) -> &'static str {
    match raw {
        Some("home") => "home",
        Some("users") => "users",
        Some("org") => "org",
        Some("audit") => "audit",
        Some("admin") => "admin",
        Some("trash") => "trash",
        Some("wiki") => "wiki",
        Some("alerts") => "alerts",
        Some("settings") => "settings",
        Some("admin_permissions") => "admin_permissions",
        Some("admin_servers") => "admin_servers",
        Some("fetch_hosts") => "fetch_hosts",
        _ => "",
    }
}

/// Parses `YYYY-MM-DD` or `YYYY-MM-DDTHH:MM` (matching `src/handlers/users_update.php`).
fn parse_expiry_moment(raw: &str) -> Option<DateTime<Utc>> {
    let trimmed = raw.trim();
    let kst = FixedOffset::east_opt(9 * 3600)?;
    if let Ok(d) = NaiveDate::parse_from_str(trimmed, "%Y-%m-%d") {
        let dt = d.and_hms_opt(23, 59, 59)?;
        return kst.from_local_datetime(&dt).single().map(|v| v.with_timezone(&Utc));
    }
    if let Ok(dt) = NaiveDateTime::parse_from_str(trimmed, "%Y-%m-%dT%H:%M") {
        return kst.from_local_datetime(&dt).single().map(|v| v.with_timezone(&Utc));
    }
    None
}

fn parse_audit_moment(raw: &str) -> Option<DateTime<Utc>> {
    let trimmed = raw.trim();
    let kst = FixedOffset::east_opt(9 * 3600)?;
    if let Ok(dt) = NaiveDateTime::parse_from_str(trimmed, "%Y-%m-%dT%H:%M") {
        return kst.from_local_datetime(&dt).single().map(|v| v.with_timezone(&Utc));
    }
    if let Ok(d) = NaiveDate::parse_from_str(trimmed, "%Y-%m-%d") {
        let dt = d.and_hms_opt(0, 0, 0)?;
        return kst.from_local_datetime(&dt).single().map(|v| v.with_timezone(&Utc));
    }
    None
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReauthRequest {
    pub password: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReasonOnlyRequest {
    pub reason_text: String,
}

pub async fn reauth_page(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let Some(sess) = resolve_session(&state, &headers).await else {
        return redirect_found("/tbox/login?to=/tbox/reauth");
    };
    if let Some(blocked) = check_forced_gate(&state, &ctx, &sess, "GET /reauth", true, false).await
    {
        return blocked;
    }
    if let Some(blocked) =
        check_consent_gate(&state, &ctx, &sess, "GET /reauth", true, Some("/tbox/reauth")).await
    {
        return blocked;
    }
    let to_key = allowlist_reauth_to(q.get("to").map(String::as_str));
    let prefs = parse_design_prefs(&headers, sess.user.high_contrast);
    let opts = ShellOptions {
        title: "비밀번호 다시 확인",
        active_nav: "admin",
        page_key: "admin",
        msg_top: false,
        help_key: None,
        alerts_pwa: false,
        acting: sess.acting,
        real_role: &sess.real_role,
        acting_team_name: None,
        sidebar_collapsed: sidebar_collapsed_from_headers(&headers),
    };
    no_store_html(
        StatusCode::OK,
        canon_pages::render_reauth_page(
            &state.config.public_assets_dir,
            &state.config.repo_root,
            &prefs,
            &to_page_user(&sess.user),
            &opts,
            to_key,
        ),
    )
}

pub async fn post_reauth(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Json(payload): Json<ReauthRequest>,
) -> Response {
    let sess = match require_gated_api_session(&state, &ctx, &headers, "POST /api/me/reauth", true)
        .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };

    if let Some(locked_until) = sess.user.locked_until {
        if locked_until > Utc::now() {
            return json_err(
                StatusCode::LOCKED,
                "로그인 시도가 많아 계정이 잠시 잠겼습니다. 10분 뒤 다시 시도하세요",
            );
        }
    }

    if payload.password.is_empty() || payload.password.len() > MAX_PASSWORD_BYTES {
        return json_err(StatusCode::BAD_REQUEST, "잘못된 요청입니다");
    }

    if !verify_argon2id_password(&payload.password, &sess.user.password_hash) {
        let _ = state
            .db
            .insert_audit_log(
                &AuditInput {
                    request_id: ctx.request_id,
                    actor_id: Some(sess.user.id),
                    actor_name: Some(&sess.user.username),
                    actor_role: Some(&sess.user.role),
                    action: "auth.reauth",
                    target_type: Some("user"),
                    target_id: Some(sess.user.id),
                    target_name: Some(&sess.user.username),
                    access_level: None,
                    result: "deny",
                    reason: Some("bad_credentials"),
                    ip: ctx.client_ip.as_deref(),
                    user_agent: ctx.user_agent.as_deref(),
                    detail: None,
                    summary: "관리 기능 비밀번호 재확인 실패",
                },
                &state.config.audit_log_file,
            )
            .await;
        let _ = state.db.record_failed_login(sess.user.id).await;
        return json_err(StatusCode::BAD_REQUEST, "잘못된 요청입니다");
    }

    let Ok(reauth_until) = state
        .db
        .set_session_reauth(&sess.session_id, sess.user.id, REAUTH_MINUTES)
        .await
    else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    };

    let detail = json!({ "window_minutes": REAUTH_MINUTES });
    let _ = state
        .db
        .insert_audit_log(
            &AuditInput {
                request_id: ctx.request_id,
                actor_id: Some(sess.user.id),
                actor_name: Some(&sess.user.username),
                actor_role: Some(&sess.user.role),
                action: "auth.reauth",
                target_type: Some("user"),
                target_id: Some(sess.user.id),
                target_name: Some(&sess.user.username),
                access_level: None,
                result: "allow",
                reason: None,
                ip: ctx.client_ip.as_deref(),
                user_agent: ctx.user_agent.as_deref(),
                detail: Some(&detail),
                summary: "관리 기능 비밀번호 재확인 성공",
            },
            &state.config.audit_log_file,
        )
        .await;

    (
        StatusCode::OK,
        Json(json!({
            "ok": true,
            "reauth_until": reauth_until.to_rfc3339(),
        })),
    )
        .into_response()
}

pub async fn admin_page(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let sess = match require_admin_sudo(
        &state,
        &ctx,
        &headers,
        "role:Admin",
        "GET /admin",
        true,
        Some("/tbox/admin"),
        Some("admin"),
        false,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    let prefs = parse_design_prefs(&headers, sess.user.high_contrast);
    let opts = ShellOptions {
        title: "관리자 페이지",
        active_nav: "admin",
        page_key: "admin",
        msg_top: false,
        help_key: Some("admin"),
        alerts_pwa: false,
        acting: sess.acting,
        real_role: &sess.real_role,
        acting_team_name: None,
        sidebar_collapsed: sidebar_collapsed_from_headers(&headers),
    };
    no_store_html(
        StatusCode::OK,
        canon_pages::render_admin_page(
            &state.config.public_assets_dir,
            &state.config.repo_root,
            &prefs,
            &to_page_user(&sess.user),
            &opts,
        ),
    )
}

pub async fn get_admin_shares(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    if let Err(res) = require_admin_sudo(
        &state,
        &ctx,
        &headers,
        "role:Admin",
        "GET /api/admin/shares",
        false,
        None,
        None,
        false,
    )
    .await
    {
        return res;
    }

    let Ok(rows) = state.db.list_all_shares().await else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    };
    let links: Vec<Value> = rows
        .into_iter()
        .map(|r| {
            let status = if r.revoked_at.is_some() {
                "revoked"
            } else if r.is_expired {
                "expired"
            } else if r.download_count >= r.max_downloads {
                "exhausted"
            } else {
                "active"
            };
            json!({
                "id": r.id,
                "file_name": r.file_name,
                "issued_by": r.issued_by,
                "expires_at": r.expires_at,
                "max_downloads": r.max_downloads,
                "download_count": r.download_count,
                "revoked_at": r.revoked_at,
                "created_at": r.created_at,
                "reason_text": r.reason_text,
                "status": status,
            })
        })
        .collect();
    (StatusCode::OK, Json(json!({ "links": links }))).into_response()
}

pub async fn users_page(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let sess = match require_admin_sudo(
        &state,
        &ctx,
        &headers,
        "user.manage",
        "GET /users",
        true,
        Some("/tbox/users"),
        Some("users"),
        false,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    let prefs = parse_design_prefs(&headers, sess.user.high_contrast);
    let opts = ShellOptions {
        title: "계정 관리",
        active_nav: "users",
        page_key: "users",
        msg_top: false,
        help_key: Some("users"),
        alerts_pwa: false,
        acting: sess.acting,
        real_role: &sess.real_role,
        acting_team_name: None,
        sidebar_collapsed: sidebar_collapsed_from_headers(&headers),
    };
    no_store_html(
        StatusCode::OK,
        canon_pages::render_users_page(
            &state.config.public_assets_dir,
            &state.config.repo_root,
            &prefs,
            &to_page_user(&sess.user),
            &opts,
        ),
    )
}

pub async fn get_users(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let sess = match require_admin_sudo(
        &state,
        &ctx,
        &headers,
        "user.manage",
        "GET /api/users",
        false,
        None,
        None,
        false,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };

    let per_page = 50;
    let page = q
        .get("page")
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(1)
        .clamp(1, 100_000);

    match state.db.list_users_page(page, per_page, sess.user.id).await {
        Ok((users, total)) => (
            StatusCode::OK,
            Json(json!({
                "users": users,
                "total": total,
                "page": page,
                "per_page": per_page,
            })),
        )
            .into_response(),
        Err(_) => json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    }
}

fn has_only_allowed_keys(obj: &Map<String, Value>, allowed: &[&str]) -> bool {
    !obj.is_empty() && obj.keys().all(|k| allowed.contains(&k.as_str()))
}

fn parse_optional_team_id(val: &Value) -> Result<Option<i64>, ()> {
    match val {
        Value::Null => Ok(None),
        Value::String(s) if s.trim().is_empty() => Ok(None),
        Value::String(s) => s.trim().parse::<i64>().ok().filter(|&n| n > 0).map(Some).ok_or(()),
        Value::Number(n) => n.as_i64().filter(|&v| v > 0).map(Some).ok_or(()),
        _ => Err(()),
    }
}

pub async fn post_create_user(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Json(raw_body): Json<Value>,
) -> Response {
    let sess = match require_admin_sudo(
        &state,
        &ctx,
        &headers,
        "user.manage",
        "POST /api/users",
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

    let Some(obj) = raw_body.as_object() else {
        return json_err(StatusCode::BAD_REQUEST, "잘못된 요청입니다");
    };
    let allowed = ["username", "role", "team_id", "expires_at", "reason_text", "display_name"];
    if !has_only_allowed_keys(obj, &allowed) {
        return json_err(StatusCode::BAD_REQUEST, "잘못된 요청입니다");
    }

    let deny_create = |reason: &'static str, target_name: Option<String>, msg: &'static str, status: StatusCode| {
        let state_cl = state.clone();
        let ctx_cl = ctx.clone();
        let actor_id = sess.user.id;
        let actor_name = sess.user.username.clone();
        let actor_role = sess.user.role.clone();
        async move {
            let _ = state_cl
                .db
                .insert_audit_log(
                    &AuditInput {
                        request_id: ctx_cl.request_id,
                        actor_id: Some(actor_id),
                        actor_name: Some(&actor_name),
                        actor_role: Some(&actor_role),
                        action: "user.create",
                        target_type: Some("user"),
                        target_id: None,
                        target_name: target_name.as_deref(),
                        access_level: None,
                        result: "deny",
                        reason: Some(reason),
                        ip: ctx_cl.client_ip.as_deref(),
                        user_agent: ctx_cl.user_agent.as_deref(),
                        detail: None,
                        summary: "계정 생성 거부",
                    },
                    &state_cl.config.audit_log_file,
                )
                .await;
            json_err(status, msg)
        }
    };

    let Some(username_raw) = obj.get("username").and_then(Value::as_str) else {
        return deny_create("bad_request", None, "잘못된 요청입니다", StatusCode::BAD_REQUEST).await;
    };
    let safe_target: String = username_raw.chars().take(64).collect();
    if username_raw.bytes().any(|b| b < 0x20 || b == 0x7f) || !validate_username(username_raw) {
        return deny_create("bad_request", Some(safe_target), "잘못된 요청입니다", StatusCode::BAD_REQUEST).await;
    }
    if is_deleted_prefix(username_raw) {
        return deny_create(
            "bad_request",
            Some(safe_target),
            "탈퇴한 계정 전용 접두(deleted-)로 시작하는 아이디는 쓸 수 없습니다 — 다른 아이디로 정해 주세요",
            StatusCode::BAD_REQUEST,
        )
        .await;
    }

    let Some(role) = obj.get("role").and_then(Value::as_str) else {
        return deny_create("bad_request", Some(safe_target), "잘못된 요청입니다", StatusCode::BAD_REQUEST).await;
    };
    if !is_valid_role(role) {
        return deny_create("bad_request", Some(safe_target), "잘못된 요청입니다", StatusCode::BAD_REQUEST).await;
    }

    let team_id = match obj.get("team_id") {
        Some(v) => match parse_optional_team_id(v) {
            Ok(tid) => tid,
            Err(()) => {
                return deny_create("bad_request", Some(safe_target), "잘못된 요청입니다", StatusCode::BAD_REQUEST)
                    .await;
            }
        },
        None => None,
    };

    let expires_at = match obj.get("expires_at") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) if s.trim().is_empty() => None,
        Some(Value::String(s)) => match parse_expiry_moment(s) {
            Some(dt) => Some(dt),
            None => {
                return deny_create("bad_request", Some(safe_target), "잘못된 요청입니다", StatusCode::BAD_REQUEST)
                    .await;
            }
        },
        _ => {
            return deny_create("bad_request", Some(safe_target), "잘못된 요청입니다", StatusCode::BAD_REQUEST)
                .await;
        }
    };

    if team_id.is_some() && !allows_team(role) {
        return deny_create("bad_request", Some(safe_target), "잘못된 요청입니다", StatusCode::BAD_REQUEST).await;
    }
    if expires_at.is_none() && requires_expiry(role) {
        return deny_create("bad_request", Some(safe_target), "잘못된 요청입니다", StatusCode::BAD_REQUEST).await;
    }

    let Some(reason_text) = obj
        .get("reason_text")
        .and_then(Value::as_str)
        .and_then(validate_reason_text)
    else {
        return deny_create("bad_request", Some(safe_target), "잘못된 요청입니다", StatusCode::BAD_REQUEST).await;
    };

    let display_name = match obj.get("display_name") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => match clean_display_name(Some(s)) {
            Ok(cleaned) => cleaned,
            Err(_) => {
                return deny_create("bad_request", Some(safe_target), "잘못된 요청입니다", StatusCode::BAD_REQUEST)
                    .await;
            }
        },
        _ => {
            return deny_create("bad_request", Some(safe_target), "잘못된 요청입니다", StatusCode::BAD_REQUEST)
                .await;
        }
    };

    if let Some(tid) = team_id {
        match state.db.active_team_exists(tid).await {
            Ok(true) => {}
            Ok(false) => {
                return deny_create("bad_request", Some(safe_target), "잘못된 요청입니다", StatusCode::BAD_REQUEST)
                    .await;
            }
            Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
        }
    }

    match state.db.username_exists_ci(username_raw).await {
        Ok(true) => {
            return deny_create(
                "already_exists",
                Some(username_raw.to_string()),
                "이미 있는 아이디입니다",
                StatusCode::BAD_REQUEST,
            )
            .await;
        }
        Ok(false) => {}
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    }

    if is_review_account(username_raw) {
        return deny_create(
            "reserved_prefix",
            Some(username_raw.to_string()),
            "검토·시험 계정 전용 접두(qa_·claude_)로 시작하는 아이디는 만들 수 없습니다 — 사람 계정은 다른 이름으로 만드세요",
            StatusCode::BAD_REQUEST,
        )
        .await;
    }

    let temp_password = generate_temp_password();
    let Ok(hash) = hash_argon2id_password(&temp_password) else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    };

    let new_id = match state
        .db
        .create_user_with_temp_password(
            username_raw,
            &hash,
            role,
            team_id,
            expires_at,
            display_name.as_deref(),
        )
        .await
    {
        Ok(id) => id,
        Err(ref e) if moa_db::is_unique_violation(e) => {
            return deny_create(
                "already_exists",
                Some(username_raw.to_string()),
                "이미 있는 아이디입니다",
                StatusCode::BAD_REQUEST,
            )
            .await;
        }
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let detail = json!({
        "target_role": role,
        "target_active": true,
        "target_team": team_id,
        "expires_at": expires_at,
        "reason_text": reason_text,
        "display_name_set": display_name.is_some(),
        "temp_password_issued": true,
    });
    let _ = state
        .db
        .insert_audit_log(
            &AuditInput {
                request_id: ctx.request_id,
                actor_id: Some(sess.user.id),
                actor_name: Some(&sess.user.username),
                actor_role: Some(&sess.user.role),
                action: "user.create",
                target_type: Some("user"),
                target_id: Some(new_id),
                target_name: Some(username_raw),
                access_level: None,
                result: "allow",
                reason: None,
                ip: ctx.client_ip.as_deref(),
                user_agent: ctx.user_agent.as_deref(),
                detail: Some(&detail),
                summary: "관리자 계정 생성",
            },
            &state.config.audit_log_file,
        )
        .await;

    (
        StatusCode::CREATED,
        Json(json!({
            "id": new_id,
            "username": username_raw,
            "display_name": display_name,
            "role": role,
            "team_id": team_id,
            "expires_at": expires_at,
            "is_active": true,
            "temp_password": temp_password,
        })),
    )
        .into_response()
}

pub async fn patch_user(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(uid): AxumPath<i64>,
    Json(raw_body): Json<Value>,
) -> Response {
    let sess = match require_admin_sudo(
        &state,
        &ctx,
        &headers,
        "user.manage",
        "PATCH /api/users/{num}",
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

    if uid <= 0 {
        return json_err(StatusCode::NOT_FOUND, "찾을 수 없습니다");
    }
    let Ok(Some(target)) = state.db.find_user_by_id(uid).await else {
        return json_err(StatusCode::NOT_FOUND, "찾을 수 없습니다");
    };

    let Some(obj) = raw_body.as_object() else {
        return json_err(StatusCode::BAD_REQUEST, "잘못된 요청입니다");
    };
    let allowed = [
        "role",
        "team_id",
        "is_active",
        "expires_at",
        "reason_text",
        "display_name",
        "username",
    ];
    if !has_only_allowed_keys(obj, &allowed) {
        return json_err(StatusCode::BAD_REQUEST, "잘못된 요청입니다");
    }

    let Some(reason_text) = obj
        .get("reason_text")
        .and_then(Value::as_str)
        .and_then(validate_reason_text)
    else {
        return json_err(StatusCode::BAD_REQUEST, "잘못된 요청입니다");
    };

    let mut new_role = target.role.clone();
    if let Some(v) = obj.get("role") {
        let Some(r) = v.as_str() else {
            return json_err(StatusCode::BAD_REQUEST, "잘못된 요청입니다");
        };
        if !is_valid_role(r) {
            return json_err(StatusCode::BAD_REQUEST, "잘못된 요청입니다");
        }
        new_role = r.to_string();
    }

    let mut new_team = target.team_id;
    if let Some(v) = obj.get("team_id") {
        match parse_optional_team_id(v) {
            Ok(tid) => new_team = tid,
            Err(()) => return json_err(StatusCode::BAD_REQUEST, "잘못된 요청입니다"),
        }
    }

    let mut new_active = target.is_active;
    if let Some(v) = obj.get("is_active") {
        let Some(b) = v.as_bool() else {
            return json_err(StatusCode::BAD_REQUEST, "잘못된 요청입니다");
        };
        new_active = b;
    }

    let mut new_expires = target.expires_at;
    let mut expires_changed = false;
    if let Some(v) = obj.get("expires_at") {
        match v {
            Value::Null => new_expires = None,
            Value::String(s) if s.trim().is_empty() => new_expires = None,
            Value::String(s) => match parse_expiry_moment(s) {
                Some(dt) => new_expires = Some(dt),
                None => return json_err(StatusCode::BAD_REQUEST, "잘못된 요청입니다"),
            },
            _ => return json_err(StatusCode::BAD_REQUEST, "잘못된 요청입니다"),
        }
        expires_changed = true;
    }

    let mut new_display_name = target.display_name.clone();
    if let Some(v) = obj.get("display_name") {
        match v {
            Value::Null => new_display_name = None,
            Value::String(s) => match clean_display_name(Some(s)) {
                Ok(cleaned) => new_display_name = cleaned,
                Err(_) => return json_err(StatusCode::BAD_REQUEST, "잘못된 요청입니다"),
            },
            _ => return json_err(StatusCode::BAD_REQUEST, "잘못된 요청입니다"),
        }
    }

    let mut new_username = target.username.clone();
    if let Some(v) = obj.get("username") {
        if ["role", "team_id", "is_active", "expires_at"]
            .iter()
            .any(|k| obj.contains_key(*k))
        {
            return json_err(StatusCode::BAD_REQUEST, "잘못된 요청입니다");
        }
        let Some(u_str) = v.as_str() else {
            return json_err(
                StatusCode::BAD_REQUEST,
                "아이디 형식이 맞지 않습니다 — 소문자·숫자·_ . - 로 3~64자입니다",
            );
        };
        if u_str.bytes().any(|b| b < 0x20 || b == 0x7f) || !validate_username(u_str) {
            return json_err(
                StatusCode::BAD_REQUEST,
                "아이디 형식이 맞지 않습니다 — 소문자·숫자·_ . - 로 3~64자입니다",
            );
        }
        if u_str != target.username && is_deleted_prefix(u_str) {
            return json_err(
                StatusCode::BAD_REQUEST,
                "탈퇴한 계정 전용 접두(deleted-)로 시작하는 아이디는 쓸 수 없습니다 — 다른 아이디로 정해 주세요",
            );
        }
        new_username = u_str.to_string();
    }

    if new_team.is_some() && !allows_team(&new_role) {
        return json_err(StatusCode::BAD_REQUEST, "잘못된 요청입니다");
    }
    if new_expires.is_none() && requires_expiry(&new_role) {
        return json_err(StatusCode::BAD_REQUEST, "잘못된 요청입니다");
    }
    if new_team.is_some() && new_team != target.team_id {
        if let Some(tid) = new_team {
            match state.db.active_team_exists(tid).await {
                Ok(true) => {}
                Ok(false) => return json_err(StatusCode::BAD_REQUEST, "잘못된 요청입니다"),
                Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
            }
        }
    }

    let role_changed = new_role != target.role;
    let team_changed = new_team != target.team_id;
    let active_changed = new_active != target.is_active;
    let name_changed = new_display_name != target.display_name;
    let username_changed = new_username != target.username;

    if !role_changed && !team_changed && !active_changed && !expires_changed && !name_changed && !username_changed {
        return json_err(StatusCode::BAD_REQUEST, "잘못된 요청입니다");
    }

    if uid == sess.user.id {
        let _ = state
            .db
            .insert_audit_log(
                &AuditInput {
                    request_id: ctx.request_id,
                    actor_id: Some(sess.user.id),
                    actor_name: Some(&sess.user.username),
                    actor_role: Some(&sess.user.role),
                    action: "user.role_change",
                    target_type: Some("user"),
                    target_id: Some(uid),
                    target_name: Some(&target.username),
                    access_level: None,
                    result: "deny",
                    reason: Some("self_change"),
                    ip: ctx.client_ip.as_deref(),
                    user_agent: ctx.user_agent.as_deref(),
                    detail: None,
                    summary: "자기 자신의 계정 변경 거부",
                },
                &state.config.audit_log_file,
            )
            .await;
        return json_err(
            StatusCode::BAD_REQUEST,
            "자기 자신에게는 쓸 수 없습니다 — 내 계정 화면을 이용하세요",
        );
    }

    let loses_admin = role_changed && new_role != ROLE_ADMIN;
    let turning_off = active_changed && !new_active;
    if target.role == ROLE_ADMIN && target.is_active && (loses_admin || turning_off) {
        let other_admins = state.db.count_other_active_admins(uid).await.unwrap_or(0);
        if other_admins == 0 {
            let _ = state
                .db
                .insert_audit_log(
                    &AuditInput {
                        request_id: ctx.request_id,
                        actor_id: Some(sess.user.id),
                        actor_name: Some(&sess.user.username),
                        actor_role: Some(&sess.user.role),
                        action: "user.role_change",
                        target_type: Some("user"),
                        target_id: Some(uid),
                        target_name: Some(&target.username),
                        access_level: None,
                        result: "deny",
                        reason: Some("last_admin"),
                        ip: ctx.client_ip.as_deref(),
                        user_agent: ctx.user_agent.as_deref(),
                        detail: None,
                        summary: "마지막 활성 관리자 보호 거부",
                    },
                    &state.config.audit_log_file,
                )
                .await;
            return json_err(
                StatusCode::BAD_REQUEST,
                "마지막 활성 관리자는 강등하거나 비활성화할 수 없습니다",
            );
        }
    }

    if username_changed {
        if is_review_account(&target.username) {
            return json_err(
                StatusCode::BAD_REQUEST,
                "검토·시험 계정의 아이디는 바꿀 수 없습니다 — 검토 요청과 사람 행동을 가르는 표식입니다",
            );
        }
        match state.db.username_exists_ci(&new_username).await {
            Ok(true) => return json_err(StatusCode::BAD_REQUEST, "이미 있는 아이디입니다"),
            Ok(false) => {}
            Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
        }
        if is_review_account(&new_username) {
            return json_err(
                StatusCode::BAD_REQUEST,
                "검토·시험 계정 전용 접두(qa_·claude_)로 시작하는 아이디는 만들 수 없습니다 — 사람 계정은 다른 이름으로 만드세요",
            );
        }
    }

    let revoke_sessions = role_changed || team_changed || (active_changed && !new_active);
    let revoke_passkey_reason = if active_changed && !new_active {
        Some("deactivate")
    } else if role_changed {
        Some("role_change")
    } else {
        None
    };
    let sessions_revoked = match state
        .db
        .update_user_admin(
            uid,
            &new_username,
            new_display_name.as_deref(),
            &new_role,
            new_team,
            new_active,
            new_expires,
            revoke_sessions,
            sess.user.id,
            revoke_passkey_reason,
        )
        .await
    {
        Ok(rev) => rev,
        Err(ref e) if moa_db::is_unique_violation(e) => {
            return json_err(StatusCode::BAD_REQUEST, "이미 있는 아이디입니다");
        }
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let action = if active_changed {
        if new_active {
            "user.activate"
        } else {
            "user.deactivate"
        }
    } else if (name_changed || username_changed) && !expires_changed && !role_changed && !team_changed {
        "user.update"
    } else if expires_changed && !role_changed && !team_changed {
        "user.expiry_change"
    } else {
        "user.role_change"
    };

    let mut changed_fields = Vec::new();
    for (field, changed) in [
        ("role", role_changed),
        ("team_id", team_changed),
        ("is_active", active_changed),
        ("expires_at", expires_changed),
        ("display_name", name_changed),
        ("username", username_changed),
    ] {
        if changed {
            changed_fields.push(field);
        }
    }

    let detail = json!({
        "before": {
            "role": target.role,
            "team_id": target.team_id,
            "is_active": target.is_active,
            "expires_at": target.expires_at,
        },
        "after": {
            "role": new_role,
            "team_id": new_team,
            "is_active": new_active,
            "expires_at": new_expires,
        },
        "target_role": new_role,
        "target_active": new_active,
        "sessions_revoked": sessions_revoked,
        "reason_text": reason_text,
        "changed_fields": changed_fields,
    });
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
                target_id: Some(uid),
                target_name: Some(&target.username),
                access_level: None,
                result: "allow",
                reason: None,
                ip: ctx.client_ip.as_deref(),
                user_agent: ctx.user_agent.as_deref(),
                detail: Some(&detail),
                summary: "관리자 계정 정보 변경",
            },
            &state.config.audit_log_file,
        )
        .await;

    (
        StatusCode::OK,
        Json(json!({
            "id": uid,
            "username": new_username,
            "display_name": new_display_name,
            "role": new_role,
            "team_id": new_team,
            "is_active": new_active,
            "expires_at": new_expires,
            "sessions_revoked": sessions_revoked,
        })),
    )
        .into_response()
}

async fn load_target_for_reset(state: &AppState, uid: i64) -> Result<UserRow, Response> {
    if uid <= 0 {
        return Err(json_err(StatusCode::NOT_FOUND, "찾을 수 없습니다"));
    }
    match state.db.find_user_by_id(uid).await {
        Ok(Some(u)) => Ok(u),
        Ok(None) => Err(json_err(StatusCode::NOT_FOUND, "찾을 수 없습니다")),
        Err(_) => Err(json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류")),
    }
}

pub async fn post_reset_user_password(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(uid): AxumPath<i64>,
    Json(payload): Json<ReasonOnlyRequest>,
) -> Response {
    let sess = match require_admin_sudo(
        &state,
        &ctx,
        &headers,
        "user.manage",
        "POST /api/users/{num}/password/reset",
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

    let target = match load_target_for_reset(&state, uid).await {
        Ok(u) => u,
        Err(res) => return res,
    };

    let Some(reason_text) = validate_reason_text(&payload.reason_text) else {
        return json_err(StatusCode::BAD_REQUEST, "잘못된 요청입니다");
    };

    if uid == sess.user.id {
        let _ = state
            .db
            .insert_audit_log(
                &AuditInput {
                    request_id: ctx.request_id,
                    actor_id: Some(sess.user.id),
                    actor_name: Some(&sess.user.username),
                    actor_role: Some(&sess.user.role),
                    action: "user.password_reset",
                    target_type: Some("user"),
                    target_id: Some(uid),
                    target_name: Some(&target.username),
                    access_level: None,
                    result: "deny",
                    reason: Some("self_change"),
                    ip: ctx.client_ip.as_deref(),
                    user_agent: ctx.user_agent.as_deref(),
                    detail: None,
                    summary: "본인 임시 비밀번호 재발급 거부",
                },
                &state.config.audit_log_file,
            )
            .await;
        return json_err(
            StatusCode::BAD_REQUEST,
            "자기 자신에게는 쓸 수 없습니다 — 내 계정 화면을 이용하세요",
        );
    }

    let temp_password = generate_temp_password();
    let Ok(hash) = hash_argon2id_password(&temp_password) else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    };
    let Ok(sessions_revoked) = state.db.reset_user_password(uid, &hash, sess.user.id).await else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    };

    let detail = json!({
        "reason_text": reason_text,
        "temp_password_issued": true,
        "sessions_revoked": sessions_revoked,
        "target_role": target.role,
        "target_active": target.is_active,
    });
    let _ = state
        .db
        .insert_audit_log(
            &AuditInput {
                request_id: ctx.request_id,
                actor_id: Some(sess.user.id),
                actor_name: Some(&sess.user.username),
                actor_role: Some(&sess.user.role),
                action: "user.password_reset",
                target_type: Some("user"),
                target_id: Some(uid),
                target_name: Some(&target.username),
                access_level: None,
                result: "allow",
                reason: None,
                ip: ctx.client_ip.as_deref(),
                user_agent: ctx.user_agent.as_deref(),
                detail: Some(&detail),
                summary: "임시 비밀번호 재발급",
            },
            &state.config.audit_log_file,
        )
        .await;

    (
        StatusCode::OK,
        Json(json!({ "ok": true, "temp_password": temp_password })),
    )
        .into_response()
}

pub async fn post_reset_user_mfa(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(uid): AxumPath<i64>,
    Json(payload): Json<ReasonOnlyRequest>,
) -> Response {
    let sess = match require_admin_sudo(
        &state,
        &ctx,
        &headers,
        "user.manage",
        "POST /api/users/{num}/mfa/reset",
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

    let target = match load_target_for_reset(&state, uid).await {
        Ok(u) => u,
        Err(res) => return res,
    };

    let Some(reason_text) = validate_reason_text(&payload.reason_text) else {
        return json_err(StatusCode::BAD_REQUEST, "잘못된 요청입니다");
    };

    if uid == sess.user.id {
        let _ = state
            .db
            .insert_audit_log(
                &AuditInput {
                    request_id: ctx.request_id,
                    actor_id: Some(sess.user.id),
                    actor_name: Some(&sess.user.username),
                    actor_role: Some(&sess.user.role),
                    action: "user.mfa_reset",
                    target_type: Some("user"),
                    target_id: Some(uid),
                    target_name: Some(&target.username),
                    access_level: None,
                    result: "deny",
                    reason: Some("self_change"),
                    ip: ctx.client_ip.as_deref(),
                    user_agent: ctx.user_agent.as_deref(),
                    detail: None,
                    summary: "본인 2단계 인증 초기화 거부",
                },
                &state.config.audit_log_file,
            )
            .await;
        return json_err(
            StatusCode::BAD_REQUEST,
            "자기 자신에게는 쓸 수 없습니다 — 내 계정 화면을 이용하세요",
        );
    }

    let Ok(sessions_revoked) = state.db.reset_user_mfa(uid, sess.user.id).await else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    };

    let detail = json!({
        "reason_text": reason_text,
        "sessions_revoked": sessions_revoked,
        "target_role": target.role,
        "target_active": target.is_active,
    });
    let _ = state
        .db
        .insert_audit_log(
            &AuditInput {
                request_id: ctx.request_id,
                actor_id: Some(sess.user.id),
                actor_name: Some(&sess.user.username),
                actor_role: Some(&sess.user.role),
                action: "user.mfa_reset",
                target_type: Some("user"),
                target_id: Some(uid),
                target_name: Some(&target.username),
                access_level: None,
                result: "allow",
                reason: None,
                ip: ctx.client_ip.as_deref(),
                user_agent: ctx.user_agent.as_deref(),
                detail: Some(&detail),
                summary: "2단계 인증 초기화",
            },
            &state.config.audit_log_file,
        )
        .await;

    (StatusCode::OK, Json(json!({ "ok": true }))).into_response()
}

pub async fn org_page(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let sess = match require_admin_sudo(
        &state,
        &ctx,
        &headers,
        "org.manage",
        "GET /org",
        true,
        Some("/tbox/org"),
        Some("org"),
        false,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    let prefs = parse_design_prefs(&headers, sess.user.high_contrast);
    let opts = ShellOptions {
        title: "조직·권한",
        active_nav: "org",
        page_key: "org",
        msg_top: false,
        help_key: Some("org"),
        alerts_pwa: false,
        acting: sess.acting,
        real_role: &sess.real_role,
        acting_team_name: None,
        sidebar_collapsed: sidebar_collapsed_from_headers(&headers),
    };
    no_store_html(
        StatusCode::OK,
        canon_pages::render_org_page(
            &state.config.public_assets_dir,
            &state.config.repo_root,
            &prefs,
            &to_page_user(&sess.user),
            &opts,
        ),
    )
}

pub async fn get_org_teams(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    if let Err(res) = require_admin_sudo(
        &state,
        &ctx,
        &headers,
        "org.manage",
        "GET /api/org/teams",
        false,
        None,
        None,
        false,
    )
    .await
    {
        return res;
    }

    match state.db.list_org_teams().await {
        Ok(teams) => (StatusCode::OK, Json(json!({ "teams": teams }))).into_response(),
        Err(_) => json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TeamCreateRequest {
    pub name: String,
    pub reason_text: String,
}

pub async fn post_create_team(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Json(payload): Json<TeamCreateRequest>,
) -> Response {
    let sess = match require_admin_sudo(
        &state,
        &ctx,
        &headers,
        "org.manage",
        "POST /api/org/teams",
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

    let Some(name) = validate_team_name(&payload.name) else {
        return json_err(StatusCode::BAD_REQUEST, "잘못된 요청입니다");
    };
    let Some(reason_text) = validate_reason_text(&payload.reason_text) else {
        return json_err(StatusCode::BAD_REQUEST, "잘못된 요청입니다");
    };

    match state.db.team_name_exists_ci(&name, None).await {
        Ok(true) => {
            let _ = state
                .db
                .insert_audit_log(
                    &AuditInput {
                        request_id: ctx.request_id,
                        actor_id: Some(sess.user.id),
                        actor_name: Some(&sess.user.username),
                        actor_role: Some(&sess.user.role),
                        action: "team.create",
                        target_type: Some("team"),
                        target_id: None,
                        target_name: Some(&name),
                        access_level: None,
                        result: "deny",
                        reason: Some("already_exists"),
                        ip: ctx.client_ip.as_deref(),
                        user_agent: ctx.user_agent.as_deref(),
                        detail: None,
                        summary: "팀 생성 거부 (중복 이름)",
                    },
                    &state.config.audit_log_file,
                )
                .await;
            return json_err(StatusCode::CONFLICT, "이미 있는 이름입니다");
        }
        Ok(false) => {}
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    }

    let team = match state.db.create_team(&name).await {
        Ok(t) => t,
        Err(ref e) if moa_db::is_unique_violation(e) => {
            return json_err(StatusCode::CONFLICT, "이미 있는 이름입니다");
        }
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let detail = json!({ "reason_text": reason_text });
    let _ = state
        .db
        .insert_audit_log(
            &AuditInput {
                request_id: ctx.request_id,
                actor_id: Some(sess.user.id),
                actor_name: Some(&sess.user.username),
                actor_role: Some(&sess.user.role),
                action: "team.create",
                target_type: Some("team"),
                target_id: Some(team.id),
                target_name: Some(&team.name),
                access_level: None,
                result: "allow",
                reason: None,
                ip: ctx.client_ip.as_deref(),
                user_agent: ctx.user_agent.as_deref(),
                detail: Some(&detail),
                summary: "팀 생성",
            },
            &state.config.audit_log_file,
        )
        .await;

    (StatusCode::CREATED, Json(json!({ "team": team }))).into_response()
}

pub async fn patch_team(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(team_id): AxumPath<i64>,
    Json(raw_body): Json<Value>,
) -> Response {
    let sess = match require_admin_sudo(
        &state,
        &ctx,
        &headers,
        "org.manage",
        "PATCH /api/org/teams/{num}",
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

    let Ok(Some((_id, current_name, current_active))) = state.db.find_team_basic(team_id).await
    else {
        return json_err(StatusCode::NOT_FOUND, "찾을 수 없습니다");
    };

    let Some(obj) = raw_body.as_object() else {
        return json_err(StatusCode::BAD_REQUEST, "잘못된 요청입니다");
    };
    if !has_only_allowed_keys(obj, &["name", "is_active", "reason_text"]) {
        return json_err(StatusCode::BAD_REQUEST, "잘못된 요청입니다");
    }
    let Some(reason_text) = obj
        .get("reason_text")
        .and_then(Value::as_str)
        .and_then(validate_reason_text)
    else {
        return json_err(StatusCode::BAD_REQUEST, "잘못된 요청입니다");
    };

    let new_name = match obj.get("name") {
        Some(v) => match v.as_str().and_then(validate_team_name) {
            Some(n) => n,
            None => return json_err(StatusCode::BAD_REQUEST, "잘못된 요청입니다"),
        },
        None => current_name.clone(),
    };
    let new_active = match obj.get("is_active") {
        Some(v) => match v.as_bool() {
            Some(b) => b,
            None => return json_err(StatusCode::BAD_REQUEST, "잘못된 요청입니다"),
        },
        None => current_active,
    };

    let name_changed = new_name != current_name;
    let active_changed = new_active != current_active;
    if !name_changed && !active_changed {
        return json_err(StatusCode::BAD_REQUEST, "잘못된 요청입니다");
    }

    if active_changed && !new_active {
        let active_members = state.db.count_active_team_members(team_id).await.unwrap_or(1);
        if active_members > 0 {
            let _ = state
                .db
                .insert_audit_log(
                    &AuditInput {
                        request_id: ctx.request_id,
                        actor_id: Some(sess.user.id),
                        actor_name: Some(&sess.user.username),
                        actor_role: Some(&sess.user.role),
                        action: "team.update",
                        target_type: Some("team"),
                        target_id: Some(team_id),
                        target_name: Some(&current_name),
                        access_level: None,
                        result: "deny",
                        reason: Some("team_has_members"),
                        ip: ctx.client_ip.as_deref(),
                        user_agent: ctx.user_agent.as_deref(),
                        detail: None,
                        summary: "팀 비활성화 거부 (구성원 존재)",
                    },
                    &state.config.audit_log_file,
                )
                .await;
            return json_err(
                StatusCode::BAD_REQUEST,
                "활성 구성원이 있는 팀은 비활성화할 수 없습니다 — 먼저 구성원을 다른 팀으로 옮기세요",
            );
        }
    }

    if name_changed {
        match state.db.team_name_exists_ci(&new_name, Some(team_id)).await {
            Ok(true) => return json_err(StatusCode::CONFLICT, "이미 있는 이름입니다"),
            Ok(false) => {}
            Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
        }
    }

    let team = match state.db.update_team(team_id, &new_name, new_active).await {
        Ok(t) => t,
        Err(ref e) if moa_db::is_unique_violation(e) => {
            return json_err(StatusCode::CONFLICT, "이미 있는 이름입니다");
        }
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let mut before = Map::new();
    let mut after = Map::new();
    if name_changed {
        before.insert("name".into(), json!(current_name));
        after.insert("name".into(), json!(new_name));
    }
    if active_changed {
        before.insert("is_active".into(), json!(current_active));
        after.insert("is_active".into(), json!(new_active));
    }
    let detail = json!({
        "before": before,
        "after": after,
        "reason_text": reason_text,
    });
    let _ = state
        .db
        .insert_audit_log(
            &AuditInput {
                request_id: ctx.request_id,
                actor_id: Some(sess.user.id),
                actor_name: Some(&sess.user.username),
                actor_role: Some(&sess.user.role),
                action: "team.update",
                target_type: Some("team"),
                target_id: Some(team_id),
                target_name: Some(&team.name),
                access_level: None,
                result: "allow",
                reason: None,
                ip: ctx.client_ip.as_deref(),
                user_agent: ctx.user_agent.as_deref(),
                detail: Some(&detail),
                summary: "팀 정보 변경",
            },
            &state.config.audit_log_file,
        )
        .await;

    (StatusCode::OK, Json(json!({ "team": team }))).into_response()
}

pub async fn get_team_members(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(team_id): AxumPath<i64>,
) -> Response {
    if let Err(res) = require_admin_sudo(
        &state,
        &ctx,
        &headers,
        "org.manage",
        "GET /api/org/teams/{num}/members",
        false,
        None,
        None,
        false,
    )
    .await
    {
        return res;
    }

    let Ok(Some((id, name, is_active))) = state.db.find_team_basic(team_id).await else {
        return json_err(StatusCode::NOT_FOUND, "찾을 수 없습니다");
    };
    let Ok(members) = state.db.list_team_members(team_id).await else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    };

    (
        StatusCode::OK,
        Json(json!({
            "team": { "id": id, "name": name, "is_active": is_active },
            "members": members,
        })),
    )
        .into_response()
}

const ORG_RULES: [&str; 4] = [
    "팀 등급의 ✓ 는 「같은 팀일 때」라는 뜻입니다. 관리자는 모든 팀을 봅니다.",
    "지우기·고치기는 관리자가 모든 파일, 팀장은 본인이 올린 파일과 자기 팀 파일, 직원은 본인이 올린 파일만, 손님은 할 수 없습니다.",
    "등급을 낮추는 변경(보는 사람이 늘어나는 변경)은 관리자만 할 수 있습니다.",
    "「개인」 등급은 이 표에 없습니다 — 주인과 주인이 권한을 준 사람만 봅니다(관리자도 목록에는 보이지 않고, 주소로 열면 감사에 남습니다).",
];

const MATRIX_EDIT_RULES: [&str; 7] = [
    "관리자(Admin) 행의 네 칸은 전부 켜진 채 고정입니다 — 관리자가 스스로를 잠그지 못하게 하기 위해서입니다.",
    "「올리기」를 켜려면 같은 칸의 「읽기」도 켜져 있어야 합니다 (읽지 못하는 등급에 올릴 수는 없습니다).",
    "손님(Guest)의 관리자(admin-only) 칸은 꺼진 채 고정입니다.",
    "바뀌는 칸이 하나도 없는 요청은 거부됩니다 — 사유만 남기는 기록을 만들지 않기 위해서입니다.",
    "「읽기」는 등급 순서(공개 → 사내 → 팀 → 관리자)로 앞에서부터 연속이어야 합니다 — 사내를 끈 채 팀만 켤 수는 없습니다.",
    "변경에는 사유와 2단계 인증 코드가 필요하고, 칸마다 이전값 → 새값이 감사 로그에 남습니다.",
    "「개인」 등급은 이 표에 없습니다 — 역할이 아니라 사람으로 정합니다(주인과 주인이 권한을 준 사람만 봅니다).",
];

pub async fn get_org_permissions(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    if let Err(res) = require_admin_sudo(
        &state,
        &ctx,
        &headers,
        "org.manage",
        "GET /api/org/permissions",
        false,
        None,
        None,
        false,
    )
    .await
    {
        return res;
    }

    let Ok(permissions) = state.db.list_matrix_16().await else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    };
    (
        StatusCode::OK,
        Json(json!({
            "permissions": permissions,
            "rules": ORG_RULES,
            "editable": false,
        })),
    )
        .into_response()
}

pub async fn admin_permissions_page(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let sess = match require_admin_sudo(
        &state,
        &ctx,
        &headers,
        "role:Admin",
        "GET /admin/permissions",
        true,
        Some("/tbox/admin/permissions"),
        Some("admin_permissions"),
        false,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    let prefs = parse_design_prefs(&headers, sess.user.high_contrast);
    let opts = ShellOptions {
        title: "권한 매트릭스 편집",
        active_nav: "admin",
        page_key: "admin",
        msg_top: false,
        help_key: Some("permissions"),
        alerts_pwa: false,
        acting: sess.acting,
        real_role: &sess.real_role,
        acting_team_name: None,
        sidebar_collapsed: sidebar_collapsed_from_headers(&headers),
    };
    no_store_html(
        StatusCode::OK,
        canon_pages::render_admin_permissions_page(
            &state.config.public_assets_dir,
            &state.config.repo_root,
            &prefs,
            &to_page_user(&sess.user),
            &opts,
        ),
    )
}

pub async fn get_admin_permissions(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    if let Err(res) = require_admin_sudo(
        &state,
        &ctx,
        &headers,
        "role:Admin",
        "GET /api/admin/permissions",
        false,
        None,
        None,
        false,
    )
    .await
    {
        return res;
    }

    let Ok(rows) = state.db.list_matrix_16().await else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    };

    let matrix: Vec<Value> = rows
        .into_iter()
        .map(|r| {
            let locked = locked_permission_cell(&r.role, &r.access_level);
            json!({
                "role": r.role,
                "access_level": r.access_level,
                "can_read": r.can_read,
                "can_upload": r.can_upload,
                "locked": locked.is_some(),
                "locked_reason": locked.map(|v| v.3),
            })
        })
        .collect();

    (
        StatusCode::OK,
        Json(json!({
            "matrix": matrix,
            "rules": MATRIX_EDIT_RULES,
        })),
    )
        .into_response()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PermissionChangePayloadItem {
    pub role: String,
    pub access_level: String,
    pub can_read: bool,
    pub can_upload: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AdminPermissionsPatchRequest {
    pub changes: Vec<PermissionChangePayloadItem>,
    pub otp: String,
    pub reason_text: String,
}

pub async fn patch_admin_permissions(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Json(payload): Json<AdminPermissionsPatchRequest>,
) -> Response {
    let sess = match require_admin_sudo(
        &state,
        &ctx,
        &headers,
        "role:Admin",
        "PATCH /api/admin/permissions",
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

    let Some(reason_text) = validate_reason_text(&payload.reason_text) else {
        return json_err(StatusCode::BAD_REQUEST, "잘못된 요청입니다");
    };
    let otp = payload.otp.trim();
    if otp.len() != 6 || !otp.bytes().all(|b| b.is_ascii_digit()) {
        return json_err(StatusCode::BAD_REQUEST, "인증 앱의 6자리 코드를 입력하세요");
    }

    if !sess.user.mfa_enabled {
        return json_err(StatusCode::BAD_REQUEST, "먼저 2단계 인증을 설정해야 합니다");
    }
    let Some(secret) = sess.user.mfa_secret.as_deref() else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    };
    let now = Utc::now().timestamp();
    let Some(step) = totp::verify_step(secret, otp, 0, now) else {
        let _ = state.db.record_failed_login(sess.user.id).await;
        let _ = state
            .db
            .insert_audit_log(
                &AuditInput {
                    request_id: ctx.request_id,
                    actor_id: Some(sess.user.id),
                    actor_name: Some(&sess.user.username),
                    actor_role: Some(&sess.user.role),
                    action: "permission.change",
                    target_type: Some("system"),
                    target_id: None,
                    target_name: Some("permissions"),
                    access_level: None,
                    result: "deny",
                    reason: Some("bad_code"),
                    ip: ctx.client_ip.as_deref(),
                    user_agent: ctx.user_agent.as_deref(),
                    detail: None,
                    summary: "권한 매트릭스 변경 거부 (인증 코드 오류)",
                },
                &state.config.audit_log_file,
            )
            .await;
        return json_err(StatusCode::BAD_REQUEST, "잘못된 요청입니다");
    };
    if sess.user.mfa_last_step.is_some_and(|last| step <= last) {
        let _ = state.db.record_failed_login(sess.user.id).await;
        let _ = state
            .db
            .insert_audit_log(
                &AuditInput {
                    request_id: ctx.request_id,
                    actor_id: Some(sess.user.id),
                    actor_name: Some(&sess.user.username),
                    actor_role: Some(&sess.user.role),
                    action: "permission.change",
                    target_type: Some("system"),
                    target_id: None,
                    target_name: Some("permissions"),
                    access_level: None,
                    result: "deny",
                    reason: Some("code_reused"),
                    ip: ctx.client_ip.as_deref(),
                    user_agent: ctx.user_agent.as_deref(),
                    detail: None,
                    summary: "권한 매트릭스 변경 거부 (이미 사용된 인증 코드)",
                },
                &state.config.audit_log_file,
            )
            .await;
        return json_err(StatusCode::BAD_REQUEST, "잘못된 요청입니다");
    }

    // Consume TOTP step immediately so a rejected invariant attempt cannot reuse the same code.
    if state.db.mark_mfa_step(sess.user.id, step).await.is_err() {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    let Ok(current_rows) = state.db.list_matrix_16().await else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    };
    if current_rows.len() != 16 {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    let current_refs: Vec<(&str, &str, bool, bool)> = current_rows
        .iter()
        .map(|r| (r.role.as_str(), r.access_level.as_str(), r.can_read, r.can_upload))
        .collect();
    let wanted: Vec<PermissionCellChange> = payload
        .changes
        .into_iter()
        .map(|c| PermissionCellChange {
            role: c.role,
            access_level: c.access_level,
            can_read: c.can_read,
            can_upload: c.can_upload,
        })
        .collect();

    let diffs = match validate_permission_matrix_changes(&current_refs, &wanted) {
        Ok(d) => d,
        Err(v) => {
            let detail = json!({ "rule": v.rule });
            let _ = state
                .db
                .insert_audit_log(
                    &AuditInput {
                        request_id: ctx.request_id,
                        actor_id: Some(sess.user.id),
                        actor_name: Some(&sess.user.username),
                        actor_role: Some(&sess.user.role),
                        action: "permission.change",
                        target_type: Some("system"),
                        target_id: None,
                        target_name: Some("permissions"),
                        access_level: None,
                        result: "deny",
                        reason: Some("invariant"),
                        ip: ctx.client_ip.as_deref(),
                        user_agent: ctx.user_agent.as_deref(),
                        detail: Some(&detail),
                        summary: "권한 매트릭스 변경 거부 (불변 규칙 위반)",
                    },
                    &state.config.audit_log_file,
                )
                .await;
            return json_err(
                StatusCode::BAD_REQUEST,
                "바꿀 수 없는 항목이거나 규칙에 어긋나는 값입니다",
            );
        }
    };

    let audit_base = AuditInput {
        request_id: ctx.request_id,
        actor_id: Some(sess.user.id),
        actor_name: Some(&sess.user.username),
        actor_role: Some(&sess.user.role),
        action: "permission.change",
        target_type: Some("system"),
        target_id: None,
        target_name: Some("permissions"),
        access_level: None,
        result: "allow",
        reason: None,
        ip: ctx.client_ip.as_deref(),
        user_agent: ctx.user_agent.as_deref(),
        detail: None,
        summary: "권한 매트릭스 변경",
    };

    if let Err(err) = state
        .db
        .apply_permission_changes_with_audit(
            &diffs,
            &audit_base,
            &reason_text,
            &state.config.audit_log_file,
        )
        .await
    {
        tracing::error!(request_id = %ctx.request_id, error = %err, "tbox_perm update failed");
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    let Ok(updated_rows) = state.db.list_matrix_16().await else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    };
    let matrix: Vec<Value> = updated_rows
        .into_iter()
        .map(|r| {
            let locked = locked_permission_cell(&r.role, &r.access_level);
            json!({
                "role": r.role,
                "access_level": r.access_level,
                "can_read": r.can_read,
                "can_upload": r.can_upload,
                "locked": locked.is_some(),
                "locked_reason": locked.map(|v| v.3),
            })
        })
        .collect();
    let changed_out: Vec<Value> = diffs
        .into_iter()
        .map(|d| {
            json!({
                "role": d.role,
                "access_level": d.access_level,
                "before": { "can_read": d.before_read, "can_upload": d.before_upload },
                "after": { "can_read": d.after_read, "can_upload": d.after_upload },
            })
        })
        .collect();

    (
        StatusCode::OK,
        Json(json!({
            "ok": true,
            "changed": changed_out,
            "matrix": matrix,
        })),
    )
        .into_response()
}

pub async fn audit_page(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let sess = match require_admin_sudo(
        &state,
        &ctx,
        &headers,
        "audit.read",
        "GET /audit",
        true,
        Some("/tbox/audit"),
        Some("audit"),
        false,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    let prefs = parse_design_prefs(&headers, sess.user.high_contrast);
    let opts = ShellOptions {
        title: "감사 로그",
        active_nav: "audit",
        page_key: "audit",
        msg_top: false,
        help_key: Some("audit"),
        alerts_pwa: false,
        acting: sess.acting,
        real_role: &sess.real_role,
        acting_team_name: None,
        sidebar_collapsed: sidebar_collapsed_from_headers(&headers),
    };
    no_store_html(
        StatusCode::OK,
        canon_pages::render_audit_page(
            &state.config.public_assets_dir,
            &state.config.repo_root,
            &prefs,
            &to_page_user(&sess.user),
            &opts,
        ),
    )
}

pub async fn get_audit(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let sess = match require_admin_sudo(
        &state,
        &ctx,
        &headers,
        "audit.read",
        "GET /api/audit",
        false,
        None,
        None,
        false,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };

    let allowed_actions: HashSet<&str> = [
        "auth.login",
        "auth.logout",
        "auth.required",
        "csrf",
        "authz.route",
        "file.upload",
        "file.fetch",
        "file.download",
        "file.delete",
        "file.update",
        "file.level_change",
        "audit.view",
        "file.purge",
        "backup.run",
        "backup.restore",
        "audit.integrity",
        "alert.raised",
        "file.restore",
        "folder.create",
        "folder.update",
        "folder.delete",
        "user.create",
        "user.role_change",
        "user.expiry_change",
        "user.update",
        "user.deactivate",
        "user.activate",
        "user.expired",
        "auth.password_change",
        "auth.mfa_enroll",
        "auth.mfa_disable",
        "auth.mfa",
        "user.mfa_enable",
        "user.mfa_disable",
        "user.password_change",
        "auth.gate",
        "user.password_reset",
        "user.mfa_reset",
        "share.create",
        "share.revoke",
        "share.download",
        "auth.lock",
        "auth.reauth",
        "team.create",
        "team.update",
        "permission.change",
    ]
    .into_iter()
    .collect();

    let code_ok = |s: &str| {
        !s.is_empty()
            && s.len() <= 40
            && s.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
    };

    let mut filters = AuditQueryFilters::default();
    let mut applied = Map::new();

    if let Some(actor) = q.get("actor").map(|s| s.trim()).filter(|s| !s.is_empty() && s.len() <= 64) {
        if actor.len() == 12 && actor.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
            filters.login_ref = Some(actor.to_string());
            applied.insert("login_ref".into(), json!(actor));
        } else {
            filters.actor = Some(actor.to_string());
            applied.insert("actor".into(), json!(actor));
        }
    }
    if let Some(from_str) = q.get("from").map(|s| s.trim()).filter(|s| !s.is_empty()) {
        if let Some(dt) = parse_audit_moment(from_str) {
            filters.from = Some(dt);
            applied.insert("from".into(), json!(from_str));
        }
    }
    if let Some(to_str) = q.get("to").map(|s| s.trim()).filter(|s| !s.is_empty()) {
        if let Some(dt) = parse_audit_moment(to_str) {
            filters.to = Some(dt);
            applied.insert("to".into(), json!(to_str));
        }
    }
    if let Some(ip_str) = q.get("ip").map(|s| s.trim()).filter(|s| !s.is_empty() && s.len() <= 45) {
        if ip_str.parse::<std::net::IpAddr>().is_ok() {
            filters.ip = Some(ip_str.to_string());
            applied.insert("ip".into(), json!(ip_str));
        }
    }
    if let Some(target_str) = q.get("target").map(|s| s.trim()).filter(|s| !s.is_empty()) {
        let clipped: String = target_str.chars().take(200).collect();
        filters.target = Some(clipped.clone());
        applied.insert("target".into(), json!(clipped));
    }
    if let Some(lvl) = q.get("level").map(|s| s.trim()) {
        if matches!(lvl, "public" | "internal" | "team" | "admin-only" | "private") {
            filters.level = Some(lvl.to_string());
            applied.insert("level".into(), json!(lvl));
        }
    }
    if let Some(act) = q.get("action").map(|s| s.trim()) {
        if allowed_actions.contains(act) {
            filters.action = Some(act.to_string());
            applied.insert("action".into(), json!(act));
        }
    }
    if let Some(res) = q.get("result").map(|s| s.trim()) {
        if matches!(res, "allow" | "deny" | "error") {
            filters.result = Some(res.to_string());
            applied.insert("result".into(), json!(res));
        }
    }
    if let Some(reason) = q.get("reason").map(|s| s.trim()).filter(|s| code_ok(s)) {
        filters.reason = Some(reason.to_string());
        applied.insert("reason".into(), json!(reason));
    }
    if let Some(granted) = q.get("granted_by").map(|s| s.trim()).filter(|s| code_ok(s)) {
        filters.granted_by = Some(granted.to_string());
        applied.insert("granted_by".into(), json!(granted));
    }

    let page = q
        .get("page")
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(1)
        .clamp(1, 100_000);
    let per_page = 20;

    // Record audit.view BEFORE running SELECT so every audit inspection leaves a trail.
    let audit_detail = if applied.is_empty() {
        None
    } else {
        Some(json!({ "filters": applied }))
    };
    if state
        .db
        .insert_audit_log(
            &AuditInput {
                request_id: ctx.request_id,
                actor_id: Some(sess.user.id),
                actor_name: Some(&sess.user.username),
                actor_role: Some(&sess.user.role),
                action: "audit.view",
                target_type: Some("system"),
                target_id: None,
                target_name: Some("audit_logs"),
                access_level: None,
                result: "allow",
                reason: None,
                ip: ctx.client_ip.as_deref(),
                user_agent: ctx.user_agent.as_deref(),
                detail: audit_detail.as_ref(),
                summary: "감사 로그 조회",
            },
            &state.config.audit_log_file,
        )
        .await
        .is_err()
    {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    match state.db.query_audit_logs(&filters, page, per_page).await {
        Ok((rows, total)) => (
            StatusCode::OK,
            Json(json!({
                "rows": rows,
                "total": total,
                "page": page,
                "per_page": per_page,
            })),
        )
            .into_response(),
        Err(_) => json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    }
}

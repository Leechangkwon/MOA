use std::sync::Arc;

use axum::http::header::{CACHE_CONTROL, COOKIE, LOCATION};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{Html, IntoResponse, Json, Response};
use chrono::Utc;
use moa_core::authz::{
    can_admin, can_community_write, next_forced_step, requires_reauth, token_scope_allows,
    ROLE_GUEST,
};
use moa_core::security::{
    constant_time_eq, csrf_token, sha256_hex, validate_username, LEGACY_COOKIE_NAME,
    SESSION_COOKIE_NAME,
};
use moa_core::{AppConfig, RequestContext};
use moa_db::audit::AuditInput;
use moa_db::auth::SessionUser;
use moa_db::models::UserRow;
use moa_db::Database;
use moa_web::assets::{asset_url, load_legal_docs_config};
use moa_web::html::DesignPrefs;
use moa_web::pages::PageUser;
use serde_json::{json, Value};
use uuid::Uuid;

#[derive(Clone)]
pub struct CommunityState {
    pub db: Database,
    pub config: Arc<AppConfig>,
}

pub const COMMUNITY_API_TOKEN_ROUTES: &[&str] = &[
    "GET /api/work/whiteboards",
    "GET /api/work/whiteboards/{id}",
    "GET /api/work/whiteboards/{id}/image",
    "GET /api/work/whiteboards/{id}/events",
    "POST /api/work/whiteboards/{id}/minutes",
    "GET /api/work/projects",
    "GET /api/work/documents",
    "POST /api/work/documents",
    "GET /api/work/documents/{id}",
    "PATCH /api/work/documents/{id}",
    "GET /api/travel-plans",
    "POST /api/travel-plans",
    "GET /api/travel-plans/{id}",
    "PATCH /api/travel-plans/{id}",
    "POST /api/travel-plans/{id}/records",
    "GET /api/me/space",
    "POST /api/pages",
    "GET /api/pages/{id}",
    "GET /api/search",
    "GET /api/pages",
    "GET /api/spaces",
];

pub fn parse_uuid_str(s: &str) -> Option<Uuid> {
    if s.len() != 36
        || !s
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f' | b'-'))
    {
        return None;
    }
    let parts: Vec<&str> = s.split('-').collect();
    if parts.len() != 5
        || parts[0].len() != 8
        || parts[1].len() != 4
        || parts[2].len() != 4
        || parts[3].len() != 4
        || parts[4].len() != 12
    {
        return None;
    }
    Uuid::parse_str(s).ok()
}

pub fn parse_pos_num(s: &str) -> Option<i64> {
    if s.is_empty() || s.len() > 9 || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse::<i64>().ok().filter(|&n| n > 0)
}

pub fn is_valid_username_param(s: &str) -> bool {
    validate_username(s)
}

pub fn json_err(status: StatusCode, msg: &str) -> Response {
    (status, Json(json!({ "error": msg }))).into_response()
}

pub fn bad_req(msg: &str) -> Response {
    json_err(StatusCode::BAD_REQUEST, msg)
}

pub fn redirect_found(dest: &str) -> Response {
    (StatusCode::FOUND, [(LOCATION, dest)]).into_response()
}

pub fn redirect_permanent(dest: &str) -> Response {
    (StatusCode::PERMANENT_REDIRECT, [(LOCATION, dest)]).into_response()
}

pub fn no_store_html(status: StatusCode, body: String) -> Response {
    let mut res = (status, Html(body)).into_response();
    res.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    res
}

pub fn parse_cookie(headers: &HeaderMap, name: &str) -> Option<String> {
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

pub fn parse_design_prefs(headers: &HeaderMap, high_contrast: bool) -> DesignPrefs {
    let design = parse_cookie(headers, "qaredi_design");
    let theme = parse_cookie(headers, "qaredi_theme");
    let wordmark = parse_cookie(headers, "qaredi_wordmark");
    let motion = parse_cookie(headers, "qaredi_motion");
    DesignPrefs::from_raw(
        design.as_deref(),
        theme.as_deref(),
        wordmark.as_deref(),
        motion.as_deref(),
        high_contrast,
    )
}

pub fn sidebar_collapsed(headers: &HeaderMap) -> bool {
    parse_cookie(headers, "qaredi_sidebar").as_deref() == Some("collapsed")
}

pub fn to_page_user(u: &UserRow) -> PageUser {
    PageUser {
        id: u.id,
        username: u.username.clone(),
        display_name: u.display_name.clone(),
        role: u.role.clone(),
        mfa_enabled: u.mfa_enabled,
        high_contrast: u.high_contrast,
        can_admin: can_admin(&u.role),
    }
}

pub fn is_background_request(headers: &HeaderMap) -> bool {
    headers
        .get("x-qaredi-background")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.trim() == "1")
}

pub async fn resolve_session(
    state: &CommunityState,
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
    let touch = !is_background_request(headers);
    state
        .db
        .lookup_valid_session(&hash, state.config.session_idle_min, client_ip, touch)
        .await
        .ok()
        .flatten()
}

pub fn verify_csrf_header(headers: &HeaderMap, session_hash: &str, app_secret: &str) -> bool {
    let Some(provided) = headers.get("x-csrf-token").and_then(|v| v.to_str().ok()) else {
        return false;
    };
    let expected = csrf_token(session_hash, app_secret);
    constant_time_eq(provided.trim(), &expected)
}

pub fn authorize_policy(role: &str, policy: &str) -> bool {
    match policy {
        "public" => true,
        "authenticated" | "community.read" => moa_core::authz::is_valid_role(role),
        "community.write" => can_community_write(role),
        "travel.read" => role != ROLE_GUEST && moa_core::authz::is_valid_role(role),
        "travel.write" => role != ROLE_GUEST && moa_core::authz::is_valid_role(role),
        "role:Admin" => can_admin(role),
        _ => false,
    }
}

pub async fn audit_community(
    state: &CommunityState,
    ctx: &RequestContext,
    actor: Option<&UserRow>,
    action: &str,
    target_type: Option<&str>,
    target_id: Option<i64>,
    target_name: Option<&str>,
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
                target_type,
                target_id,
                target_name,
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

pub async fn community_schema_ready(state: &CommunityState) -> bool {
    sqlx::query_scalar::<_, bool>("SELECT to_regclass('community.pages') IS NOT NULL")
        .fetch_one(state.db.pool())
        .await
        .unwrap_or(false)
}

pub fn community_not_ready(
    state: &CommunityState,
    headers: &HeaderMap,
    is_api: bool,
) -> Response {
    if is_api {
        return json_err(StatusCode::SERVICE_UNAVAILABLE, "업무는 아직 준비 중입니다");
    }
    let prefs = parse_design_prefs(headers, false);
    let css = moa_web::html::escape_html(&asset_url(&state.config.public_assets_dir, "app.css"));
    let fav = moa_web::html::escape_html(&asset_url(
        &state.config.public_assets_dir,
        "moa-favicon.svg",
    ));
    let design_css = moa_web::html::escape_html(&asset_url(
        &state.config.public_assets_dir,
        "design.css",
    ));
    let design_js = moa_web::html::escape_html(&asset_url(
        &state.config.public_assets_dir,
        "design.js",
    ));
    let design = format!(
        r#"<link rel="stylesheet" href="{design_css}"><script defer src="{design_js}"></script>"#
    );
    let attrs = prefs.html_attrs();
    let html = format!(
        r##"<!doctype html>
<html lang="ko"{attrs}>
<head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1"><meta name="color-scheme" content="light dark"><title>모아 업무</title><link rel="icon" type="image/svg+xml" href="{fav}"><link rel="stylesheet" href="{css}">{design}</head>
<body><div class="app"><main class="main"><header class="page-head"><div class="page-head__text"><h1 class="page-head__title">업무</h1><p class="page-head__sub">작업 · 프로젝트 · 문서</p></div></header><div class="notice" role="status"><p class="notice__title">아직 준비 중입니다</p><p>잠시 뒤에 다시 열어 보세요. 계속 이 화면이면 관리자에게 알려 주세요.</p><p><a href="/">자료실로 가기</a> · <a href="/">모아 홈</a></p></div></main></div></body></html>
"##
    );
    no_store_html(StatusCode::SERVICE_UNAVAILABLE, html)
}

async fn authenticate_api_token(
    state: &CommunityState,
    ctx: &RequestContext,
    headers: &HeaderMap,
    route_pattern: &str,
    required_scope: &str,
) -> Result<SessionUser, Response> {
    let Some(raw_token) = headers
        .get("x-api-token")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return Err(json_err(StatusCode::UNAUTHORIZED, "X-API-Token 헤더가 없습니다"));
    };
    if raw_token.len() > 256 {
        audit_community(
            state,
            ctx,
            None,
            "auth.token",
            Some("system"),
            None,
            Some(route_pattern),
            "deny",
            Some("bad_token"),
            None,
            "API 토큰 인증 거부",
        )
        .await;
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
        audit_community(
            state,
            ctx,
            None,
            "auth.token",
            Some("system"),
            None,
            Some(route_pattern),
            "deny",
            Some("bad_token"),
            None,
            "API 토큰 인증 거부",
        )
        .await;
        return Err(json_err(StatusCode::UNAUTHORIZED, "API 토큰이 올바르지 않습니다"));
    };
    if tok.is_expired {
        return Err(json_err(StatusCode::UNAUTHORIZED, "만료된 API 토큰입니다"));
    }
    if !tok.ip_ok {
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
        return Err(json_err(StatusCode::FORBIDDEN, "권한이 없습니다"));
    };
    let forced_next = next_forced_step(
        &user_auth.role,
        user_auth.must_change_password,
        user_auth.mfa_enabled,
        user_auth.mfa_recovery_required,
    );
    if !user_auth.is_active || user_auth.is_expired || forced_next.is_some() {
        return Err(json_err(StatusCode::FORBIDDEN, "권한이 없습니다"));
    }
    let user: UserRow = user_auth.into();
    if !token_scope_allows(&tok.scope, required_scope) {
        let det = json!({
            "token_id": tok.id,
            "token_scope": tok.scope,
            "required_scope": required_scope,
        });
        audit_community(
            state,
            ctx,
            Some(&user),
            "auth.token",
            Some("system"),
            None,
            Some(route_pattern),
            "deny",
            Some("scope_denied"),
            Some(&det),
            "API 토큰 범위 거부",
        )
        .await;
        return Err(json_err(StatusCode::FORBIDDEN, "토큰 범위가 부족합니다"));
    }
    let _ = state.db.touch_api_token(tok.id).await;
    let real_role = user.role.clone();
    let real_team_id = user.team_id;
    Ok(SessionUser {
        user,
        real_role,
        real_team_id,
        acting: false,
        acting_as: None,
        origin: "api_token".to_string(),
        token_id: Some(tok.id),
        session_id: String::new(),
        session_expires_at: Utc::now(),
        session_reauth_at: None,
        reauth_fresh: true,
    })
}

/// Full `/community/**` gate chain matching `src/community/routes.php` 1:1.
/// `route_pattern` uses module-relative notation (e.g. `"GET /api/pages/{id}"`, `"GET /p/{id}"`).
#[allow(clippy::too_many_arguments)]
pub async fn require_community(
    state: &CommunityState,
    ctx: &RequestContext,
    headers: &HeaderMap,
    policy: &str,
    route_pattern: &str,
    is_html: bool,
    check_csrf: bool,
    reauth_to_key: Option<&str>,
) -> Result<SessionUser, Response> {
    if headers.contains_key("x-api-token") && COMMUNITY_API_TOKEN_ROUTES.contains(&route_pattern) {
        let req_scope = match policy {
            "community.write" => "community.write",
            "travel.write" => "travel.write",
            "travel.read" => "travel.read",
            _ => "community.read",
        };
        let sess = authenticate_api_token(state, ctx, headers, route_pattern, req_scope).await?;
        if !authorize_policy(&sess.user.role, policy) {
            return Err(json_err(StatusCode::FORBIDDEN, "권한이 없습니다"));
        }
        if !community_schema_ready(state).await {
            return Err(community_not_ready(state, headers, true));
        }
        return Ok(sess);
    }

    let Some(sess) = resolve_session(state, headers, ctx.client_ip.as_deref()).await else {
        if is_html {
            return Err(redirect_found("/tbox/login?to=community"));
        }
        return Err(json_err(StatusCode::UNAUTHORIZED, "로그인이 필요합니다"));
    };

    if check_csrf && !verify_csrf_header(headers, &sess.session_id, &state.config.app_secret) {
        return Err(json_err(StatusCode::FORBIDDEN, "요청 검증에 실패했습니다"));
    }

    if let Some(step) = next_forced_step(
        &sess.user.role,
        sess.user.must_change_password,
        sess.user.mfa_enabled,
        sess.user.mfa_recovery_required,
    ) {
        let (reason, msg) = if step == "password_change" {
            ("password_change_required", "비밀번호를 먼저 변경해야 합니다")
        } else {
            ("mfa_setup_required", "2단계 인증을 먼저 설정해야 합니다")
        };
        let det = json!({ "next": step, "route": route_pattern });
        audit_community(
            state,
            ctx,
            Some(&sess.user),
            "auth.gate",
            Some("user"),
            Some(sess.user.id),
            Some(&sess.user.username),
            "deny",
            Some(reason),
            Some(&det),
            "최초 로그인 절차 미완료 차단",
        )
        .await;
        if is_html {
            return Err(redirect_found("/tbox/settings"));
        }
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({ "error": msg, "next": step })),
        )
            .into_response());
    }

    let legal = load_legal_docs_config(&state.config.repo_root);
    if matches!(
        state.db.needs_consent(sess.user.id, &legal.versions).await,
        Ok(true)
    ) {
        if is_html {
            return Err(redirect_found("/tbox/consent?to=%2Fcommunity%2F"));
        }
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({
                "error": "약관과 개인정보 처리방침에 먼저 동의해 주세요.",
                "next": "consent",
                "code": "consent_required",
            })),
        )
            .into_response());
    }

    if !authorize_policy(&sess.user.role, policy) {
        let det = json!({ "policy": policy, "route": route_pattern });
        audit_community(
            state,
            ctx,
            Some(&sess.user),
            "auth.deny",
            Some("system"),
            None,
            Some(route_pattern),
            "deny",
            Some("policy_denied"),
            Some(&det),
            "커뮤니티 권한 거부",
        )
        .await;
        if is_html {
            return Err(no_store_html(
                StatusCode::FORBIDDEN,
                "<h1>403 Forbidden</h1><p>권한이 없습니다</p>".to_string(),
            ));
        }
        return Err(json_err(StatusCode::FORBIDDEN, "권한이 없습니다"));
    }

    let full_pattern = if route_pattern.contains(' ') {
        let mut sp = route_pattern.splitn(2, ' ');
        let m = sp.next().unwrap_or("");
        let p = sp.next().unwrap_or("");
        format!("{m} /community{p}")
    } else {
        route_pattern.to_string()
    };

    if requires_reauth(policy, &full_pattern, &sess.origin) && !sess.reauth_fresh {
        audit_community(
            state,
            ctx,
            Some(&sess.user),
            "auth.reauth",
            Some("system"),
            None,
            Some(route_pattern),
            "deny",
            Some("reauth_required"),
            None,
            "재인증 필요",
        )
        .await;
        if is_html {
            let dest = match reauth_to_key {
                Some(to) => format!("/tbox/reauth?to={to}"),
                None => "/tbox/reauth?to=community".to_string(),
            };
            return Err(redirect_found(&dest));
        }
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({
                "error": "보안을 위해 비밀번호를 다시 확인해 주세요",
                "code": "reauth_required",
                "reauth_required": true,
            })),
        )
            .into_response());
    }

    if !community_schema_ready(state).await {
        return Err(community_not_ready(state, headers, !is_html));
    }

    Ok(sess)
}

pub fn clean_opt_text(v: Option<&Value>, max_chars: usize, allow_newlines: bool) -> Option<String> {
    let s = v?.as_str()?.replace("\r\n", "\n");
    let bad_ctrl = if allow_newlines {
        s.chars().any(|c| c.is_control() && c != '\n' && c != '\t')
    } else {
        s.chars().any(|c| c.is_control())
    };
    if bad_ctrl {
        return None;
    }
    let trimmed = s.trim();
    if trimmed.is_empty() || trimmed.chars().count() > max_chars {
        return None;
    }
    Some(trimmed.to_string())
}

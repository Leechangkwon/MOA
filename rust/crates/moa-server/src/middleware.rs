use std::net::{IpAddr, SocketAddr};

use axum::extract::{ConnectInfo, Request, State};
use axum::http::header::{
    HeaderMap, HeaderName, HeaderValue, CACHE_CONTROL, CONTENT_SECURITY_POLICY, CONTENT_TYPE,
    COOKIE, REFERRER_POLICY, SET_COOKIE, USER_AGENT, X_CONTENT_TYPE_OPTIONS, X_FRAME_OPTIONS,
};
use axum::middleware::Next;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Json, Response};
use moa_core::authz::{can_admin, next_forced_step, ROLE_GUEST};
use moa_core::security::{constant_time_eq, csrf_token, sha256_hex, LEGACY_COOKIE_NAME, SESSION_COOKIE_NAME};
use moa_db::audit::AuditInput;
use moa_db::auth::SessionUser;
use moa_web::html::DesignPrefs;
use uuid::Uuid;

use crate::router::AppState;

const CSP_VALUE: &str = "default-src 'self'; connect-src 'self'; script-src 'self'; style-src 'self'; img-src 'self' data:; object-src 'none'; base-uri 'none'; frame-ancestors 'none'";
const MESSENGER_CSP_VALUE: &str = "default-src 'self'; connect-src 'self' http://127.0.0.1:43821; script-src 'self'; style-src 'self'; img-src 'self' data:; object-src 'none'; base-uri 'none'; frame-ancestors 'none'";
const TOTP_HTML_CSP: &str = "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data:; connect-src 'self'; manifest-src 'self'; object-src 'none'; base-uri 'none'; frame-ancestors 'none'";
const TOTP_MANIFEST_CSP: &str =
    "default-src 'none'; object-src 'none'; base-uri 'none'; frame-ancestors 'none'";
const SQL_VENDOR_WORKER_CSP: &str =
    "default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; connect-src 'self' blob: data:; object-src 'none'";

/// Returns true iff any path segment starts with `.` (or encoded `%2e`), excluding
/// OAuth discovery endpoints under `/.well-known/`.
pub fn is_blocked_dot_path(path: &str) -> bool {
    if matches!(
        path,
        "/.well-known/oauth-protected-resource"
            | "/.well-known/oauth-protected-resource/mcp"
            | "/.well-known/oauth-authorization-server"
    ) {
        return false;
    }
    path.split('/').any(|seg| {
        !seg.is_empty()
            && (seg.starts_with('.') || seg.get(..3).is_some_and(|p| p.eq_ignore_ascii_case("%2e")))
    })
}

/// Returns true iff URL query contains a `v` parameter matching `^[0-9a-z]{6,40}$`
/// (matching Nginx `map $arg_v $tbox_asset_expires` in `deploy/sites/tbox-common.conf`).
pub fn has_valid_asset_version(query: Option<&str>) -> bool {
    let Some(raw) = query else {
        return false;
    };
    raw.split('&').any(|pair| {
        let Some((k, v)) = pair.split_once('=') else {
            return false;
        };
        k == "v"
            && (6..=40).contains(&v.len())
            && v.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'z'))
    })
}

pub use moa_core::RequestContext;

/// Emits an HTTP `302 Found` redirect matching PHP `Http::redirect()`.
pub fn redirect_found(dest: &str) -> Response {
    (
        StatusCode::FOUND,
        [(axum::http::header::LOCATION, dest)],
    )
        .into_response()
}

/// Attaches strict security headers and populates `RequestContext` (request ID, trusted client IP, UA).
pub async fn security_headers(
    State(state): State<AppState>,
    mut req: Request,
    next: Next,
) -> Response {
    let request_id = Uuid::new_v4();
    let method = req.method().clone();
    let path = req.uri().path().to_string();
    let query = req.uri().query().map(str::to_string);

    let peer_ip = req
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|ci| ci.0.ip());
    let client_ip = extract_client_ip(req.headers(), peer_ip, &state.config.trusted_proxy_ips)
        .map(|ip| ip.to_string());
    let user_agent = req
        .headers()
        .get(USER_AGENT)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.chars().take(256).collect::<String>());

    req.extensions_mut().insert(RequestContext {
        request_id,
        client_ip,
        user_agent,
    });

    let mut res = if is_blocked_dot_path(&path) {
        (StatusCode::NOT_FOUND, "Not Found").into_response()
    } else {
        next.run(req).await
    };

    let is_asset = path.starts_with("/tbox/assets/");
    let status = res.status();
    let headers = res.headers_mut();

    if path == "/tbox/assets/totp-generator.html" {
        headers.insert(CONTENT_SECURITY_POLICY, HeaderValue::from_static(TOTP_HTML_CSP));
        headers.insert(CACHE_CONTROL, HeaderValue::from_static("public, max-age=3600"));
    } else if path == "/tbox/assets/totp-generator.webmanifest" {
        headers.insert(
            CONTENT_SECURITY_POLICY,
            HeaderValue::from_static(TOTP_MANIFEST_CSP),
        );
        headers.insert(CACHE_CONTROL, HeaderValue::from_static("public, max-age=3600"));
        if status.is_success() || status == StatusCode::NOT_MODIFIED {
            headers.insert(
                CONTENT_TYPE,
                HeaderValue::from_static("application/manifest+json"),
            );
        }
    } else {
        if !headers.contains_key(CONTENT_SECURITY_POLICY) {
            let csp = if matches!(path.as_str(), "/tbox/messages" | "/tbox/messages/") {
                MESSENGER_CSP_VALUE
            } else if path.starts_with("/tbox/assets/sql/vendor/") {
                SQL_VENDOR_WORKER_CSP
            } else {
                CSP_VALUE
            };
            headers.insert(CONTENT_SECURITY_POLICY, HeaderValue::from_static(csp));
        }
        if !headers.contains_key(CACHE_CONTROL) {
            let cc = if is_asset {
                if has_valid_asset_version(query.as_deref()) {
                    "public, max-age=31536000"
                } else {
                    "public, max-age=604800"
                }
            } else {
                "no-store"
            };
            headers.insert(CACHE_CONTROL, HeaderValue::from_static(cc));
        }
    }

    headers.insert(X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    if !headers.contains_key(X_FRAME_OPTIONS) {
        headers.insert(X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    }
    headers.insert(REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    headers.insert(
        HeaderName::from_static("cross-origin-opener-policy"),
        HeaderValue::from_static("same-origin"),
    );

    let log_path = if path.starts_with("/community/pub/") {
        "/community/pub/[REDACTED]"
    } else if path.starts_with("/community/memories/s/") {
        "/community/memories/s/[REDACTED]"
    } else {
        path.as_str()
    };

    tracing::info!(
        request_id = %request_id,
        method = %method,
        path = %log_path,
        status = res.status().as_u16(),
        "handled request"
    );

    res
}

/// Extracts real client IP only when the TCP peer is in `trusted_proxy_ips`.
pub fn extract_client_ip(
    headers: &HeaderMap,
    peer_ip: Option<IpAddr>,
    trusted_proxies: &[IpAddr],
) -> Option<IpAddr> {
    let peer = peer_ip?;
    if trusted_proxies.iter().any(|p| p == &peer) {
        if let Some(cf_ip) = headers
            .get("cf-connecting-ip")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.trim().parse::<IpAddr>().ok())
        {
            return Some(cf_ip);
        }
        if let Some(xff_raw) = headers.get("x-forwarded-for").and_then(|v| v.to_str().ok()) {
            let mut last_valid: Option<IpAddr> = None;
            for part in xff_raw.rsplit(',') {
                if let Ok(ip) = part.trim().parse::<IpAddr>() {
                    last_valid = Some(ip);
                    if !trusted_proxies.iter().any(|p| p == &ip) {
                        return Some(ip);
                    }
                }
            }
            if let Some(ip) = last_valid {
                return Some(ip);
            }
        }
    }
    Some(peer)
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

pub fn is_background_request(headers: &HeaderMap) -> bool {
    headers
        .get("x-qaredi-background")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.trim() == "1")
}

pub async fn resolve_session_with_ip(
    state: &AppState,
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

pub async fn resolve_session(state: &AppState, headers: &HeaderMap) -> Option<SessionUser> {
    resolve_session_with_ip(state, headers, None).await
}

pub fn verify_csrf_header(headers: &HeaderMap, session_hash: &str, app_secret: &str) -> bool {
    let Some(provided) = headers.get("x-csrf-token").and_then(|v| v.to_str().ok()) else {
        return false;
    };
    let expected = csrf_token(session_hash, app_secret);
    constant_time_eq(provided.trim(), &expected)
}

pub fn append_session_cookies(
    headers: &mut HeaderMap,
    raw_token: &str,
    is_https: bool,
    max_age_secs: Option<i64>,
) {
    let max_age_attr = match max_age_secs {
        Some(secs) if secs > 0 => format!("; Max-Age={secs}"),
        _ => String::new(),
    };
    if is_https {
        let val = format!(
            "{SESSION_COOKIE_NAME}={raw_token}; Path=/; HttpOnly; SameSite=Lax; Secure{max_age_attr}"
        );
        if let Ok(hv) = HeaderValue::from_str(&val) {
            headers.append(SET_COOKIE, hv);
        }
        let drop_legacy = format!(
            "{LEGACY_COOKIE_NAME}=; Path=/; Max-Age=0; Expires=Thu, 01 Jan 1970 00:00:00 GMT; HttpOnly; SameSite=Lax; Secure"
        );
        if let Ok(hv) = HeaderValue::from_str(&drop_legacy) {
            headers.append(SET_COOKIE, hv);
        }
    } else {
        let val = format!(
            "{LEGACY_COOKIE_NAME}={raw_token}; Path=/; HttpOnly; SameSite=Lax{max_age_attr}"
        );
        if let Ok(hv) = HeaderValue::from_str(&val) {
            headers.append(SET_COOKIE, hv);
        }
    }
}

pub fn append_clear_session_cookies(headers: &mut HeaderMap, is_https: bool) {
    let secure_attr = if is_https { "; Secure" } else { "" };
    for name in [SESSION_COOKIE_NAME, LEGACY_COOKIE_NAME] {
        let val = format!(
            "{name}=; Path=/; Max-Age=0; Expires=Thu, 01 Jan 1970 00:00:00 GMT; HttpOnly; SameSite=Lax{secure_attr}"
        );
        if let Ok(hv) = HeaderValue::from_str(&val) {
            headers.append(SET_COOKIE, hv);
        }
    }
    let erp_cookie = if is_https {
        "__Host-erp_session"
    } else {
        "erp_session_local"
    };
    let erp_val = format!(
        "{erp_cookie}=; Path=/; Max-Age=0; Expires=Thu, 01 Jan 1970 00:00:00 GMT; HttpOnly; SameSite=Strict{secure_attr}"
    );
    if let Ok(hv) = HeaderValue::from_str(&erp_val) {
        headers.append(SET_COOKIE, hv);
    }
}

/// Checks Gate `[3-1]` (forced password change -> forced MFA setup).
/// Returns `Some(Response)` when blocked (`302 /tbox/` for HTML, `403` JSON for API).
pub async fn check_forced_gate(
    state: &AppState,
    ctx: &RequestContext,
    sess: &SessionUser,
    route_pattern: &str,
    is_html: bool,
    allow_on_mfa_step: bool,
) -> Option<Response> {
    let step = next_forced_step(
        &sess.real_role,
        sess.user.must_change_password,
        sess.user.mfa_enabled,
        sess.user.mfa_recovery_required,
    )?;
    if allow_on_mfa_step && step == "mfa_setup" {
        return None;
    }

    let (reason, msg) = if step == "password_change" {
        ("password_change_required", "비밀번호를 먼저 변경해야 합니다")
    } else {
        ("mfa_setup_required", "2단계 인증을 먼저 설정해야 합니다")
    };
    let detail = serde_json::json!({ "next": step, "route": route_pattern });
    let _ = state
        .db
        .insert_audit_log(
            &AuditInput {
                request_id: ctx.request_id,
                actor_id: Some(sess.user.id),
                actor_name: Some(&sess.user.username),
                actor_role: Some(&sess.user.role),
                action: "auth.gate",
                target_type: Some("user"),
                target_id: Some(sess.user.id),
                target_name: Some(&sess.user.username),
                access_level: None,
                result: "deny",
                reason: Some(reason),
                ip: ctx.client_ip.as_deref(),
                user_agent: ctx.user_agent.as_deref(),
                detail: Some(&detail),
                summary: "최초 로그인 절차 미완료 차단",
            },
            &state.config.audit_log_file,
        )
        .await;

    if is_html {
        Some(redirect_found("/tbox/"))
    } else {
        Some(
            (
                StatusCode::FORBIDDEN,
                Json(serde_json::json!({ "error": msg, "next": step })),
            )
                .into_response(),
        )
    }
}

pub async fn check_consent_gate(
    state: &AppState,
    ctx: &RequestContext,
    sess: &SessionUser,
    route_pattern: &str,
    is_html: bool,
    current_path: Option<&str>,
) -> Option<Response> {
    const CONSENT_EXEMPT: &[&str] = &[
        "GET /consent",
        "GET /api/me",
        "GET /api/me/consents",
        "POST /api/me/consents",
        "POST /api/logout",
        "GET /api/me/delete-request",
        "POST /api/me/delete-request",
        "POST /api/me/reauth",
    ];
    let normalized = route_pattern
        .replacen(" /tbox/", " /", 1)
        .replacen(" /tbox", " /", 1);
    if CONSENT_EXEMPT.contains(&route_pattern) || CONSENT_EXEMPT.contains(&normalized.as_str()) {
        return None;
    }

    let meta = moa_web::assets::load_legal_docs_config(&state.config.repo_root);
    let needs = state
        .db
        .needs_consent(sess.user.id, &meta.versions)
        .await
        .unwrap_or(false);
    if !needs {
        return None;
    }

    let detail = serde_json::json!({ "next": "consent", "route": route_pattern });
    let _ = state
        .db
        .insert_audit_log(
            &AuditInput {
                request_id: ctx.request_id,
                actor_id: Some(sess.user.id),
                actor_name: Some(&sess.user.username),
                actor_role: Some(&sess.user.role),
                action: "auth.gate",
                target_type: Some("user"),
                target_id: Some(sess.user.id),
                target_name: Some(&sess.user.username),
                access_level: None,
                result: "deny",
                reason: Some("consent_required"),
                ip: ctx.client_ip.as_deref(),
                user_agent: ctx.user_agent.as_deref(),
                detail: Some(&detail),
                summary: "약관·개인정보 처리방침 동의 필요 차단",
            },
            &state.config.audit_log_file,
        )
        .await;

    if is_html {
        let dest = match current_path {
            Some(p) if p.starts_with('/') && !p.starts_with("//") => {
                let encoded: String = p
                    .bytes()
                    .flat_map(|b| {
                        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~' | b'/') {
                            vec![b as char]
                        } else {
                            format!("%{b:02X}").chars().collect()
                        }
                    })
                    .collect();
                format!("/tbox/consent?to={encoded}")
            }
            _ => "/tbox/consent".to_string(),
        };
        Some(redirect_found(&dest))
    } else {
        Some(
            (
                StatusCode::FORBIDDEN,
                Json(serde_json::json!({
                    "error": "이용약관 동의와 개인정보 처리방침 확인을 먼저 마쳐 주세요",
                    "next": "consent",
                    "code": "consent_required",
                })),
            )
                .into_response(),
        )
    }
}

pub fn sidebar_collapsed_from_headers(headers: &HeaderMap) -> bool {
    headers
        .get(axum::http::header::COOKIE)
        .and_then(|v| v.to_str().ok())
        .and_then(|raw| {
            raw.split(';').find_map(|pair| {
                let (k, v) = pair.trim().split_once('=')?;
                (k.trim() == "qaredi_sidebar").then_some(v.trim())
            })
        })
        == Some("collapsed")
}

/// Enforces `[2] Session -> [3] CSRF -> [3-1] Forced Gate -> [3-c] Consent Gate` for API routes,
/// plus `[2-T] / [2-S]` dual `X-API-Token` authentication on the 8 allowed file/folder routes.
pub async fn require_gated_api_session(
    state: &AppState,
    ctx: &RequestContext,
    headers: &HeaderMap,
    route_pattern: &str,
    check_csrf: bool,
) -> Result<SessionUser, Response> {
    let canonical = route_pattern
        .replacen(" /tbox/", " /", 1)
        .replacen(" /tbox", " /", 1);
    let dual_token_scope = match canonical.as_str() {
        "GET /api/files" | "GET /api/files/{id}/download" | "GET /api/folders" => Some("read"),
        "POST /api/folders"
        | "PATCH /api/folders/{num}"
        | "PATCH /api/folders/{id}"
        | "PATCH /api/files/{id}" => Some("upload"),
        "DELETE /api/files/{id}" | "DELETE /api/folders/{num}" | "DELETE /api/folders/{id}" => {
            Some("delete")
        }
        _ => None,
    };
    if let Some(required_scope) = dual_token_scope {
        if crate::token_handlers::has_api_token_header(headers) {
            let tok = crate::token_handlers::require_api_token(
                state,
                ctx,
                headers,
                &canonical,
                Some(required_scope),
            )
            .await?;
            if required_scope != "read" && tok.user.role == ROLE_GUEST {
                return Err((
                    StatusCode::FORBIDDEN,
                    Json(serde_json::json!({ "error": "권한이 없습니다" })),
                )
                    .into_response());
            }
            let real_role = tok.user.role.clone();
            let real_team_id = tok.user.team_id;
            return Ok(SessionUser {
                user: tok.user,
                real_role,
                real_team_id,
                acting: false,
                acting_as: None,
                origin: "api_token".to_string(),
                token_id: None,
                session_id: String::new(),
                session_expires_at: chrono::Utc::now(),
                session_reauth_at: None,
                reauth_fresh: true,
            });
        }
    }

    let Some(sess) = resolve_session_with_ip(state, headers, ctx.client_ip.as_deref()).await else {
        return Err((
            StatusCode::UNAUTHORIZED,
            Json(serde_json::json!({ "error": "로그인이 필요합니다" })),
        )
            .into_response());
    };
    if check_csrf && !verify_csrf_header(headers, &sess.session_id, &state.config.app_secret) {
        return Err((
            StatusCode::FORBIDDEN,
            Json(serde_json::json!({ "error": "요청 검증에 실패했습니다" })),
        )
            .into_response());
    }
    if let Some(blocked) = check_forced_gate(state, ctx, &sess, route_pattern, false, false).await {
        return Err(blocked);
    }
    if let Some(blocked) = check_consent_gate(state, ctx, &sess, route_pattern, false, None).await {
        return Err(blocked);
    }
    Ok(sess)
}

/// Enforces `[2] Session -> [3] CSRF -> [3-1] Forced Gate -> [4] Admin Authz -> [3-2] 15-min Sudo Reauth`.
pub async fn require_admin_sudo(
    state: &AppState,
    ctx: &RequestContext,
    headers: &HeaderMap,
    policy: &str,
    route_pattern: &str,
    is_html: bool,
    login_redirect_to: Option<&str>,
    reauth_to_key: Option<&str>,
    check_csrf: bool,
) -> Result<SessionUser, Response> {
    let Some(sess) = resolve_session_with_ip(state, headers, ctx.client_ip.as_deref()).await else {
        if is_html {
            let target = match login_redirect_to {
                Some(to) => format!("/tbox/login?to={to}"),
                None => "/tbox/login".to_string(),
            };
            return Err(redirect_found(&target));
        }
        return Err((
            StatusCode::UNAUTHORIZED,
            Json(serde_json::json!({ "error": "로그인이 필요합니다" })),
        )
            .into_response());
    };

    if check_csrf && !verify_csrf_header(headers, &sess.session_id, &state.config.app_secret) {
        return Err((
            StatusCode::FORBIDDEN,
            Json(serde_json::json!({ "error": "요청 검증에 실패했습니다" })),
        )
            .into_response());
    }

    if let Some(blocked) = check_forced_gate(state, ctx, &sess, route_pattern, is_html, false).await
    {
        return Err(blocked);
    }
    if let Some(blocked) =
        check_consent_gate(state, ctx, &sess, route_pattern, is_html, reauth_to_key).await
    {
        return Err(blocked);
    }

    if !can_admin(&sess.user.role) {
        let detail = serde_json::json!({ "policy": policy, "route": route_pattern });
        let _ = state
            .db
            .insert_audit_log(
                &AuditInput {
                    request_id: ctx.request_id,
                    actor_id: Some(sess.user.id),
                    actor_name: Some(&sess.user.username),
                    actor_role: Some(&sess.user.role),
                    action: "authz.route",
                    target_type: Some("system"),
                    target_id: None,
                    target_name: Some(route_pattern),
                    access_level: None,
                    result: "deny",
                    reason: Some("role_not_permitted"),
                    ip: ctx.client_ip.as_deref(),
                    user_agent: ctx.user_agent.as_deref(),
                    detail: Some(&detail),
                    summary: "관리자 라우트 접근 거부",
                },
                &state.config.audit_log_file,
            )
            .await;
        return Err((
            StatusCode::FORBIDDEN,
            Json(serde_json::json!({ "error": "권한이 없습니다" })),
        )
            .into_response());
    }

    if !sess.reauth_fresh
        && moa_core::authz::requires_reauth(policy, route_pattern, &sess.origin)
    {
        let detail = serde_json::json!({ "next": "reauth", "policy": policy, "route": route_pattern });
        let _ = state
            .db
            .insert_audit_log(
                &AuditInput {
                    request_id: ctx.request_id,
                    actor_id: Some(sess.user.id),
                    actor_name: Some(&sess.user.username),
                    actor_role: Some(&sess.user.role),
                    action: "auth.gate",
                    target_type: Some("user"),
                    target_id: Some(sess.user.id),
                    target_name: Some(&sess.user.username),
                    access_level: None,
                    result: "deny",
                    reason: Some("reauth_required"),
                    ip: ctx.client_ip.as_deref(),
                    user_agent: ctx.user_agent.as_deref(),
                    detail: Some(&detail),
                    summary: "관리 기능 비밀번호 재인증 필요",
                },
                &state.config.audit_log_file,
            )
            .await;

        if is_html {
            let dest = match reauth_to_key {
                Some(key) if !key.is_empty() => format!("/tbox/reauth?to={key}"),
                _ => "/tbox/reauth".to_string(),
            };
            return Err(redirect_found(&dest));
        }

        return Err((
            StatusCode::FORBIDDEN,
            Json(serde_json::json!({
                "error": "관리 기능을 쓰려면 비밀번호를 다시 확인해야 합니다",
                "next": "reauth",
            })),
        )
            .into_response());
    }

    Ok(sess)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asset_version_validation_matches_nginx_map() {
        assert!(has_valid_asset_version(Some("v=1700000000")));
        assert!(has_valid_asset_version(Some("foo=bar&v=abc123def456")));
        assert!(has_valid_asset_version(Some("v=0123456789012345678901234567890123456789")));

        assert!(!has_valid_asset_version(None));
        assert!(!has_valid_asset_version(Some("")));
        assert!(!has_valid_asset_version(Some("v=12345")));
        assert!(!has_valid_asset_version(Some("v=ABC123")));
        assert!(!has_valid_asset_version(Some("v=../x")));
        assert!(!has_valid_asset_version(Some(
            "v=01234567890123456789012345678901234567890"
        )));
    }

    #[test]
    fn dot_path_blocking_matches_nginx_rules() {
        assert!(is_blocked_dot_path("/.env"));
        assert!(is_blocked_dot_path("/tbox/.git/config"));
        assert!(is_blocked_dot_path("/community/.htaccess"));
        assert!(is_blocked_dot_path("/tbox/%2eenv"));
        assert!(is_blocked_dot_path("/tbox/%2Egit/HEAD"));

        assert!(!is_blocked_dot_path("/.well-known/oauth-authorization-server"));
        assert!(!is_blocked_dot_path("/.well-known/oauth-protected-resource"));
        assert!(!is_blocked_dot_path("/.well-known/oauth-protected-resource/mcp"));
        assert!(!is_blocked_dot_path("/tbox/assets/app.css"));
        assert!(!is_blocked_dot_path("/community/"));
    }

    #[test]
    fn append_session_cookies_respects_remember_max_age_and_https() {
        let mut https_persistent = HeaderMap::new();
        append_session_cookies(&mut https_persistent, "tok123", true, Some(604_800));
        let vals: Vec<&str> = https_persistent
            .get_all(SET_COOKIE)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .collect();
        assert_eq!(vals.len(), 2);
        assert!(vals[0].contains("__Host-tbox_session=tok123"));
        assert!(vals[0].contains("Max-Age=604800"));
        assert!(vals[0].contains("Secure"));
        assert!(vals[1].contains("tbox_session=;"));

        let mut https_session_only = HeaderMap::new();
        append_session_cookies(&mut https_session_only, "tok123", true, None);
        let session_cookie = https_session_only
            .get(SET_COOKIE)
            .and_then(|v| v.to_str().ok())
            .expect("cookie header");
        assert!(session_cookie.contains("__Host-tbox_session=tok123"));
        assert!(!session_cookie.contains("Max-Age="));

        let mut http_persistent = HeaderMap::new();
        append_session_cookies(&mut http_persistent, "tok123", false, Some(28_800));
        let http_cookie = http_persistent
            .get(SET_COOKIE)
            .and_then(|v| v.to_str().ok())
            .expect("http cookie header");
        assert!(http_cookie.contains("tbox_session=tok123"));
        assert!(http_cookie.contains("Max-Age=28800"));
        assert!(!http_cookie.contains("Secure"));
    }

    #[test]
    fn extract_client_ip_picks_rightmost_untrusted_xff_hop() {
        let mut h = HeaderMap::new();
        h.insert(
            "x-forwarded-for",
            HeaderValue::from_static("1.2.3.4, 198.51.100.7, 127.0.0.1"),
        );
        let trusted = vec!["127.0.0.1".parse::<IpAddr>().unwrap()];
        let resolved = extract_client_ip(&h, Some("127.0.0.1".parse().unwrap()), &trusted);
        assert_eq!(resolved, Some("198.51.100.7".parse().unwrap()));
    }
}

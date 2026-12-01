use std::net::{IpAddr, SocketAddr};

use axum::extract::{ConnectInfo, Request, State};
use axum::http::header::{
    HeaderMap, HeaderName, HeaderValue, CACHE_CONTROL, CONTENT_SECURITY_POLICY, COOKIE,
    REFERRER_POLICY, SET_COOKIE, USER_AGENT, X_CONTENT_TYPE_OPTIONS, X_FRAME_OPTIONS,
};
use axum::middleware::Next;
use axum::response::Response;
use moa_core::security::{constant_time_eq, csrf_token, sha256_hex, LEGACY_COOKIE_NAME, SESSION_COOKIE_NAME};
use moa_db::auth::SessionUser;
use moa_web::html::DesignPrefs;
use uuid::Uuid;

use crate::router::AppState;

const CSP_VALUE: &str = "default-src 'self'; script-src 'self'; style-src 'self'; img-src 'self' data:; object-src 'none'; base-uri 'none'; frame-ancestors 'none'";

#[derive(Clone, Debug)]
pub struct RequestContext {
    pub request_id: Uuid,
    pub client_ip: Option<String>,
    pub user_agent: Option<String>,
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

    let is_asset = path.starts_with("/tbox/assets/");
    let mut res = next.run(req).await;
    let headers = res.headers_mut();

    if !headers.contains_key(CONTENT_SECURITY_POLICY) {
        headers.insert(CONTENT_SECURITY_POLICY, HeaderValue::from_static(CSP_VALUE));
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
    if !headers.contains_key(CACHE_CONTROL) {
        let cc = if is_asset {
            "public, max-age=86400"
        } else {
            "no-store"
        };
        headers.insert(CACHE_CONTROL, HeaderValue::from_static(cc));
    }

    tracing::info!(
        request_id = %request_id,
        method = %method,
        path = %path,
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
        if let Some(xff_ip) = headers
            .get("x-forwarded-for")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.split(',').next())
            .and_then(|s| s.trim().parse::<IpAddr>().ok())
        {
            return Some(xff_ip);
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

pub async fn resolve_session(state: &AppState, headers: &HeaderMap) -> Option<SessionUser> {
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
    state
        .db
        .lookup_valid_session(&hash, state.config.session_idle_min)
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

pub fn append_session_cookies(headers: &mut HeaderMap, raw_token: &str, is_https: bool) {
    if is_https {
        let val = format!("{SESSION_COOKIE_NAME}={raw_token}; Path=/; HttpOnly; SameSite=Lax; Secure");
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
        let val = format!("{LEGACY_COOKIE_NAME}={raw_token}; Path=/; HttpOnly; SameSite=Lax");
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
}

use std::time::Duration;

use axum::body::{to_bytes, Body};
use axum::extract::{Extension, Request, State};
use axum::http::header::{CONTENT_TYPE, COOKIE, LOCATION, SET_COOKIE};
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use chrono::Utc;
use hmac::{Hmac, Mac};
use serde_json::json;
use sha2::Sha256;

use moa_core::authz::ROLE_GUEST;

use crate::middleware::{
    check_consent_gate, check_forced_gate, parse_design_prefs, redirect_found,
    resolve_session_with_ip, RequestContext,
};
use crate::router::AppState;

type HmacSha256 = Hmac<Sha256>;

const MAX_ERP_BODY_BYTES: usize = 5 * 1024 * 1024;
const ERP_HTTPS_COOKIE: &str = "__Host-erp_session";
const ERP_LOCAL_COOKIE: &str = "erp_session_local";

/// Builds a shared loopback-only HTTP client for the ERP upstream without automatic redirect following.
pub fn build_erp_http_client() -> reqwest::Client {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(15))
        .no_proxy()
        .build()
        .expect("reqwest client for ERP upstream")
}

/// Computes lowercase hex HMAC-SHA256 signature over the base64url SSO payload.
pub fn sign_sso_payload(secret: &str, payload_b64: &str) -> String {
    let mut mac =
        HmacSha256::new_from_slice(secret.as_bytes()).expect("HMAC accepts arbitrary key length");
    mac.update(payload_b64.as_bytes());
    hex::encode(mac.finalize().into_bytes())
}

/// Strips `/erp` prefix and guarantees a leading `/`.
pub fn strip_erp_prefix(path: &str) -> &str {
    let rest = path.strip_prefix("/erp").unwrap_or(path);
    if rest.is_empty() {
        "/"
    } else {
        rest
    }
}

/// Forwards only the ERP session cookie to the ERP upstream, never MOA's `__Host-tbox_session`.
pub fn filter_erp_cookie(raw_cookie: &str, is_https: bool) -> Option<String> {
    let target = if is_https {
        ERP_HTTPS_COOKIE
    } else {
        ERP_LOCAL_COOKIE
    };
    for pair in raw_cookie.split(';') {
        let trimmed = pair.trim();
        if let Some((k, v)) = trimmed.split_once('=') {
            if k.trim() == target {
                return Some(format!("{target}={}", v.trim()));
            }
        }
    }
    None
}

fn app_url_host(app_url: &str) -> &str {
    let no_scheme = app_url
        .strip_prefix("https://")
        .or_else(|| app_url.strip_prefix("http://"))
        .unwrap_or(app_url);
    no_scheme
        .split(&['/', '?', '#'][..])
        .next()
        .unwrap_or("localhost")
}

fn is_stripped_request_header(name_lower: &str) -> bool {
    matches!(
        name_lower,
        "host" | "connection" | "transfer-encoding" | "content-length" | "cookie" | "forwarded"
    ) || name_lower.starts_with("x-forwarded-")
        || name_lower.starts_with("cf-")
        || name_lower.starts_with("x-moa-")
}

fn is_stripped_response_header(name_lower: &str) -> bool {
    matches!(
        name_lower,
        "connection" | "transfer-encoding" | "content-length" | "keep-alive" | "upgrade"
    )
}

/// Injects MOA visual preference attributes (`data-design`, `data-wordmark`, `data-theme`, etc.) into ERP HTML root.
pub fn inject_design_attrs_into_html(body: &[u8], design_attrs: &str) -> Vec<u8> {
    if design_attrs.is_empty() {
        return body.to_vec();
    }
    let Ok(html) = std::str::from_utf8(body) else {
        return body.to_vec();
    };
    if let Some(pos) = html.find("<html lang=\"ko\">") {
        let mut out = String::with_capacity(html.len() + design_attrs.len());
        out.push_str(&html[..pos]);
        out.push_str("<html lang=\"ko\"");
        out.push_str(design_attrs);
        out.push('>');
        out.push_str(&html[pos + "<html lang=\"ko\">".len()..]);
        out.into_bytes()
    } else {
        body.to_vec()
    }
}

fn expected_app_origin(app_url: &str) -> String {
    let trimmed = app_url.trim().trim_end_matches('/');
    if let Some(rest) = trimmed.strip_prefix("https://") {
        let host = rest.split(&['/', '?', '#'][..]).next().unwrap_or("");
        format!("https://{host}").to_ascii_lowercase()
    } else if let Some(rest) = trimmed.strip_prefix("http://") {
        let host = rest.split(&['/', '?', '#'][..]).next().unwrap_or("");
        format!("http://{host}").to_ascii_lowercase()
    } else {
        trimmed.to_ascii_lowercase()
    }
}

pub fn is_same_origin_request(headers: &HeaderMap, app_url: &str) -> bool {
    if let Some(sfs) = headers.get("sec-fetch-site").and_then(|v| v.to_str().ok()) {
        let low = sfs.trim().to_ascii_lowercase();
        if !low.is_empty() && !matches!(low.as_str(), "same-origin" | "none") {
            return false;
        }
    }
    if let Some(origin) = headers.get("origin").and_then(|v| v.to_str().ok()) {
        let orig_low = origin.trim().trim_end_matches('/').to_ascii_lowercase();
        if orig_low != expected_app_origin(app_url) {
            return false;
        }
    }
    true
}

pub async fn erp_root_redirect() -> Response {
    redirect_found("/erp/")
}

pub async fn proxy_erp(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    req: Request,
) -> Response {
    let raw_path = req.uri().path().to_string();
    let stripped_path = strip_erp_prefix(&raw_path).to_string();
    let is_api = stripped_path == "/api" || stripped_path.starts_with("/api/");

    let (Some(upstream_base), Some(sso_secret)) = (
        state.config.erp_upstream_url.as_deref(),
        state.config.erp_sso_secret.as_deref(),
    ) else {
        return service_unavailable(is_api, "ERP 모듈이 설정되지 않았습니다");
    };

    let (parts, body) = req.into_parts();
    let headers = parts.headers;

    let Some(sess) = resolve_session_with_ip(&state, &headers, ctx.client_ip.as_deref()).await
    else {
        if is_api {
            return (
                StatusCode::UNAUTHORIZED,
                Json(json!({ "error": "로그인이 필요합니다" })),
            )
                .into_response();
        }
        return redirect_found("/tbox/login?to=erp");
    };
    if sess.user.role == ROLE_GUEST {
        if is_api {
            return (
                StatusCode::FORBIDDEN,
                Json(json!({ "error": "게스트 계정은 ERP에 접근할 수 없습니다" })),
            )
                .into_response();
        }
        return (
            StatusCode::FORBIDDEN,
            "<!DOCTYPE html><html lang=\"ko\"><body><p>게스트 계정은 ERP에 접근할 수 없습니다.</p></body></html>",
        )
            .into_response();
    }
    if !matches!(parts.method.as_str(), "GET" | "HEAD" | "OPTIONS")
        && !is_same_origin_request(&headers, &state.config.app_url)
    {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({ "error": "교차 출처(Cross-Origin) 요청이 거부되었습니다" })),
        )
            .into_response();
    }

    let route_pattern = format!("{} /erp{}", parts.method, stripped_path);
    if let Some(blocked) =
        check_forced_gate(&state, &ctx, &sess, &route_pattern, !is_api, false).await
    {
        return blocked;
    }
    if let Some(blocked) = check_consent_gate(
        &state,
        &ctx,
        &sess,
        &route_pattern,
        !is_api,
        Some("/erp/"),
    )
    .await
    {
        return blocked;
    }

    let query = parts
        .uri
        .query()
        .map(|q| format!("?{q}"))
        .unwrap_or_default();
    let target_url = format!("{upstream_base}{stripped_path}{query}");

    let Ok(method) = reqwest::Method::from_bytes(parts.method.as_str().as_bytes()) else {
        return (StatusCode::BAD_REQUEST, "Invalid method").into_response();
    };

    let body_bytes = match to_bytes(body, MAX_ERP_BODY_BYTES).await {
        Ok(b) => b,
        Err(_) => {
            return (
                StatusCode::PAYLOAD_TOO_LARGE,
                Json(json!({ "error": "요청 크기가 제한을 초과했습니다" })),
            )
                .into_response();
        }
    };

    let mut out_headers = reqwest::header::HeaderMap::new();
    for (name, value) in &headers {
        let lower = name.as_str().to_ascii_lowercase();
        if is_stripped_request_header(&lower) {
            continue;
        }
        if let (Ok(rn), Ok(rv)) = (
            reqwest::header::HeaderName::from_bytes(name.as_str().as_bytes()),
            reqwest::header::HeaderValue::from_bytes(value.as_bytes()),
        ) {
            out_headers.append(rn, rv);
        }
    }

    if let Some(raw_cookie) = headers.get(COOKIE).and_then(|v| v.to_str().ok()) {
        if let Some(erp_cookie) = filter_erp_cookie(raw_cookie, state.config.is_https()) {
            if let Ok(rv) = reqwest::header::HeaderValue::from_str(&erp_cookie) {
                out_headers.insert(reqwest::header::COOKIE, rv);
            }
        }
    }

    let public_host = app_url_host(&state.config.app_url);
    if let Ok(hv) = reqwest::header::HeaderValue::from_str(public_host) {
        out_headers.insert(reqwest::header::HOST, hv);
    }
    let proto = if state.config.is_https() {
        "https"
    } else {
        "http"
    };
    out_headers.insert(
        reqwest::header::HeaderName::from_static("x-forwarded-proto"),
        reqwest::header::HeaderValue::from_static(proto),
    );
    out_headers.insert(
        reqwest::header::HeaderName::from_static("x-forwarded-prefix"),
        reqwest::header::HeaderValue::from_static("/erp"),
    );
    let client_ip = ctx.client_ip.as_deref().unwrap_or("127.0.0.1");
    if let Ok(ip_val) = reqwest::header::HeaderValue::from_str(client_ip) {
        out_headers.insert(
            reqwest::header::HeaderName::from_static("cf-connecting-ip"),
            ip_val,
        );
    }

    let display_name = sess
        .user
        .display_name
        .as_deref()
        .filter(|s| !s.is_empty())
        .unwrap_or(&sess.user.username);
    let moa_sid: String = sess.session_id.chars().take(16).collect();
    let payload_json = json!({
        "uid": sess.user.id,
        "username": sess.user.username,
        "name": display_name,
        "role": sess.user.role,
        "moa_sid": moa_sid,
        "acting": sess.acting,
        "ts": Utc::now().timestamp(),
    });
    let payload_b64 = URL_SAFE_NO_PAD.encode(payload_json.to_string().as_bytes());
    let sig_hex = sign_sso_payload(sso_secret, &payload_b64);

    if let (Ok(pv), Ok(sv)) = (
        reqwest::header::HeaderValue::from_str(&payload_b64),
        reqwest::header::HeaderValue::from_str(&sig_hex),
    ) {
        out_headers.insert(
            reqwest::header::HeaderName::from_static("x-moa-sso-payload"),
            pv,
        );
        out_headers.insert(
            reqwest::header::HeaderName::from_static("x-moa-sso-sig"),
            sv,
        );
    }

    let mut builder = state.erp_http.request(method, &target_url).headers(out_headers);
    if !body_bytes.is_empty() {
        builder = builder.body(body_bytes);
    }

    let upstream_res = match builder.send().await {
        Ok(r) => r,
        Err(err) => {
            tracing::error!(request_id = %ctx.request_id, error = %err, "ERP upstream request failed");
            return service_unavailable(is_api, "ERP 서버에 연결할 수 없습니다");
        }
    };

    let status = StatusCode::from_u16(upstream_res.status().as_u16())
        .unwrap_or(StatusCode::BAD_GATEWAY);
    let mut resp_headers = HeaderMap::new();
    for (name, value) in upstream_res.headers() {
        let lower = name.as_str().to_ascii_lowercase();
        if is_stripped_response_header(&lower) {
            continue;
        }
        if lower == "set-cookie" {
            if let Ok(av) = HeaderValue::from_bytes(value.as_bytes()) {
                resp_headers.append(SET_COOKIE, av);
            }
            continue;
        }
        if lower == "location" {
            if let Ok(av) = HeaderValue::from_bytes(value.as_bytes()) {
                resp_headers.insert(LOCATION, av);
            }
            continue;
        }
        if let (Ok(an), Ok(av)) = (
            HeaderName::from_bytes(name.as_str().as_bytes()),
            HeaderValue::from_bytes(value.as_bytes()),
        ) {
            resp_headers.append(an, av);
        }
    }

    let mut resp_bytes = match upstream_res.bytes().await {
        Ok(b) => b.to_vec(),
        Err(err) => {
            tracing::error!(request_id = %ctx.request_id, error = %err, "ERP upstream body read failed");
            return service_unavailable(is_api, "ERP 응답을 읽지 못했습니다");
        }
    };

    let is_html_response = status.is_success()
        && resp_headers
            .get(CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|ct| ct.to_ascii_lowercase().contains("text/html"));
    if is_html_response {
        let prefs = parse_design_prefs(&headers, sess.user.high_contrast);
        let attrs = prefs.html_attrs();
        resp_bytes = inject_design_attrs_into_html(&resp_bytes, &attrs);
    }

    let mut out = Response::new(Body::from(resp_bytes));
    *out.status_mut() = status;
    *out.headers_mut() = resp_headers;
    out
}

fn service_unavailable(is_api: bool, message: &str) -> Response {
    if is_api {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({ "error": message })),
        )
            .into_response()
    } else {
        (StatusCode::SERVICE_UNAVAILABLE, message.to_string()).into_response()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_erp_prefix_safely() {
        assert_eq!(strip_erp_prefix("/erp"), "/");
        assert_eq!(strip_erp_prefix("/erp/"), "/");
        assert_eq!(strip_erp_prefix("/erp/api/self/state"), "/api/self/state");
        assert_eq!(strip_erp_prefix("/erp/styles.css"), "/styles.css");
    }

    #[test]
    fn filters_only_erp_session_cookie_and_drops_moa_cookie() {
        let raw = "__Host-tbox_session=moasecret123; qaredi_design=moa; __Host-erp_session=erpsecret456";
        assert_eq!(
            filter_erp_cookie(raw, true).as_deref(),
            Some("__Host-erp_session=erpsecret456")
        );
        assert_eq!(filter_erp_cookie("__Host-tbox_session=moasecret123", true), None);
        assert_eq!(
            filter_erp_cookie("erp_session_local=local789; __Host-erp_session=bad", false)
                .as_deref(),
            Some("erp_session_local=local789")
        );
    }

    #[test]
    fn strips_client_spoofed_headers() {
        assert!(is_stripped_request_header("x-moa-sso-payload"));
        assert!(is_stripped_request_header("x-moa-sso-sig"));
        assert!(is_stripped_request_header("x-moa-anything"));
        assert!(is_stripped_request_header("x-forwarded-for"));
        assert!(is_stripped_request_header("cf-connecting-ip"));
        assert!(is_stripped_request_header("cookie"));
        assert!(!is_stripped_request_header("x-csrf-token"));
        assert!(!is_stripped_request_header("content-type"));
    }

    #[test]
    fn hmac_signature_is_deterministic_hex() {
        let sig1 = sign_sso_payload("0123456789abcdef0123456789abcdef", "eyJ1aWQiOjF9");
        let sig2 = sign_sso_payload("0123456789abcdef0123456789abcdef", "eyJ1aWQiOjF9");
        assert_eq!(sig1.len(), 64);
        assert_eq!(sig1, sig2);
        assert_ne!(
            sig1,
            sign_sso_payload("different-secret-0123456789abcdef", "eyJ1aWQiOjF9")
        );
    }

    #[test]
    fn injects_design_attrs_into_erp_html_root_only() {
        let sample = b"<!doctype html>\n<html lang=\"ko\">\n<head></head></html>";
        let attrs = r#" data-design="astra" data-motion="auto" data-wordmark="c" data-theme="dark""#;
        let injected = inject_design_attrs_into_html(sample, attrs);
        let s = std::str::from_utf8(&injected).unwrap();
        assert!(s.contains(r#"<html lang="ko" data-design="astra" data-motion="auto" data-wordmark="c" data-theme="dark">"#));

        let non_html = b"body { color: #000; }";
        assert_eq!(inject_design_attrs_into_html(non_html, attrs), non_html);
    }

    #[test]
    fn enforces_same_origin_on_erp_mutations() {
        let mut ok_h = HeaderMap::new();
        ok_h.insert("origin", HeaderValue::from_static("https://moa.qaredi.com"));
        ok_h.insert("sec-fetch-site", HeaderValue::from_static("same-origin"));
        assert!(is_same_origin_request(&ok_h, "https://moa.qaredi.com"));

        let mut evil_origin = HeaderMap::new();
        evil_origin.insert("origin", HeaderValue::from_static("https://evil.example"));
        assert!(!is_same_origin_request(&evil_origin, "https://moa.qaredi.com"));

        let mut cross_site = HeaderMap::new();
        cross_site.insert("sec-fetch-site", HeaderValue::from_static("cross-site"));
        assert!(!is_same_origin_request(&cross_site, "https://moa.qaredi.com"));
    }
}

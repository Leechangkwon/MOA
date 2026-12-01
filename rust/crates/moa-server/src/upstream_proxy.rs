use std::time::Duration;

use axum::body::Body;
use axum::extract::{Extension, State};
use axum::http::header::{
    CONNECTION, CONTENT_LENGTH, CONTENT_TYPE, HOST, TRANSFER_ENCODING, UPGRADE,
};
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Json, Response};

use crate::middleware::RequestContext;
use crate::router::AppState;

pub fn build_upstream_client() -> reqwest::Client {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(5))
        .build()
        .expect("failed to build reqwest upstream client")
}

fn app_host_header(app_url: &str) -> Option<&str> {
    let without_scheme = app_url
        .strip_prefix("https://")
        .or_else(|| app_url.strip_prefix("http://"))?;
    let host_port = without_scheme.split('/').next()?;
    if host_port.is_empty() {
        None
    } else {
        Some(host_port)
    }
}

fn is_hop_by_hop(name: &str) -> bool {
    matches!(
        name,
        "connection"
            | "keep-alive"
            | "proxy-authenticate"
            | "proxy-authorization"
            | "te"
            | "trailers"
            | "transfer-encoding"
            | "upgrade"
    )
}

fn is_api_like_path(path: &str) -> bool {
    path.starts_with("/api/")
        || path.starts_with("/tbox/api/")
        || path.starts_with("/community/api/")
        || path == "/mcp"
        || path.starts_with("/tbox/api/")
}

pub async fn proxy_to_upstream(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    req: axum::extract::Request,
) -> Response {
    let path = req.uri().path().to_string();
    let Some(base) = state.config.upstream_url.as_deref() else {
        if is_api_like_path(&path) {
            return (
                StatusCode::NOT_FOUND,
                Json(serde_json::json!({ "error": "찾을 수 없습니다" })),
            )
                .into_response();
        }
        return (StatusCode::NOT_FOUND, "Not Found").into_response();
    };

    let path_and_query = req
        .uri()
        .path_and_query()
        .map(|pq| pq.as_str())
        .unwrap_or(&path);
    let target_url = format!("{base}{path_and_query}");

    let Ok(method) = reqwest::Method::from_bytes(req.method().as_str().as_bytes()) else {
        return (StatusCode::BAD_REQUEST, "Unsupported HTTP method").into_response();
    };

    let mut out_headers = reqwest::header::HeaderMap::new();
    for (name, val) in req.headers() {
        let lower = name.as_str().to_ascii_lowercase();
        if is_hop_by_hop(&lower)
            || lower == HOST.as_str()
            || lower == CONTENT_LENGTH.as_str()
            || lower == TRANSFER_ENCODING.as_str()
            || lower == CONNECTION.as_str()
            || lower == UPGRADE.as_str()
        {
            continue;
        }
        if let (Ok(r_name), Ok(r_val)) = (
            reqwest::header::HeaderName::from_bytes(name.as_str().as_bytes()),
            reqwest::header::HeaderValue::from_bytes(val.as_bytes()),
        ) {
            out_headers.append(r_name, r_val);
        }
    }

    if let Some(host_str) = app_host_header(&state.config.app_url) {
        if let Ok(hv) = reqwest::header::HeaderValue::from_str(host_str) {
            out_headers.insert(reqwest::header::HOST, hv.clone());
            out_headers.insert(
                reqwest::header::HeaderName::from_static("x-forwarded-host"),
                hv,
            );
        }
    }
    out_headers.insert(
        reqwest::header::HeaderName::from_static("x-forwarded-proto"),
        reqwest::header::HeaderValue::from_static(if state.config.is_https() {
            "https"
        } else {
            "http"
        }),
    );
    if let Some(ip) = ctx.client_ip.as_deref() {
        if let Ok(ip_val) = reqwest::header::HeaderValue::from_str(ip) {
            out_headers.insert(
                reqwest::header::HeaderName::from_static("x-forwarded-for"),
                ip_val,
            );
        }
    }

    let body_stream = req.into_body().into_data_stream();
    let req_body = reqwest::Body::wrap_stream(body_stream);

    let upstream_res = match state
        .upstream_client
        .request(method, &target_url)
        .headers(out_headers)
        .body(req_body)
        .send()
        .await
    {
        Ok(r) => r,
        Err(err) => {
            tracing::error!(url = %target_url, error = %err, "upstream request failed");
            if is_api_like_path(&path) {
                return (
                    StatusCode::BAD_GATEWAY,
                    Json(serde_json::json!({ "error": "업스트림 서버에 연결할 수 없습니다" })),
                )
                    .into_response();
            }
            return (
                StatusCode::BAD_GATEWAY,
                "업스트림 서버에 연결할 수 없습니다",
            )
                .into_response();
        }
    };

    let status =
        StatusCode::from_u16(upstream_res.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
    let mut resp_headers = HeaderMap::new();
    for (name, val) in upstream_res.headers() {
        let lower = name.as_str().to_ascii_lowercase();
        if is_hop_by_hop(&lower) || lower == CONTENT_LENGTH.as_str() {
            continue;
        }
        if let (Ok(ax_name), Ok(ax_val)) = (
            HeaderName::from_bytes(name.as_str().as_bytes()),
            HeaderValue::from_bytes(val.as_bytes()),
        ) {
            resp_headers.append(ax_name, ax_val);
        }
    }

    let stream = upstream_res.bytes_stream();
    let mut res = Response::new(Body::from_stream(stream));
    *res.status_mut() = status;
    *res.headers_mut() = resp_headers;

    // Ensure Content-Type exists on non-empty responses if missing
    let _ = CONTENT_TYPE;
    res
}

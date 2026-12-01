use std::io::{BufRead, BufReader};
use std::path::Path;

use axum::extract::{Extension, Path as AxumPath, State};
use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use moa_core::webpush;
use moa_db::audit::AuditInput;
use serde::Deserialize;
use serde_json::json;

use crate::middleware::{parse_design_prefs, require_admin_sudo, sidebar_collapsed_from_headers, RequestContext};
use crate::router::{no_store_html, to_page_user, AppState};
use moa_web::{assets::asset_url, canon_pages, shell::ShellOptions};

const EMBEDDED_ALERTS_SW: &str = include_str!("../assets/alerts-sw.js");
const MAX_SUBSCRIPTIONS_PER_ADMIN: usize = 3;

pub async fn get_alerts_app_page(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let sess = match require_admin_sudo(
        &state,
        &ctx,
        &headers,
        "role:Admin",
        "GET /tbox/alerts-app",
        true,
        Some("/tbox/alerts-app"),
        Some("alerts"),
        false,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };

    let push_ready = state
        .db
        .list_user_push_subscriptions(sess.user.id)
        .await
        .is_ok()
        && webpush::read_public_key_file(Path::new(webpush::PUBLIC_KEY_FILE)).is_some();

    let prefs = parse_design_prefs(&headers, sess.user.high_contrast);
    let team_name = match sess.user.team_id {
        Some(tid) if sess.acting => state.db.get_team_name(tid).await.ok().flatten(),
        _ => None,
    };
    let opts = ShellOptions {
        title: "휴대폰 경보",
        active_nav: "admin",
        page_key: "admin",
        msg_top: true,
        help_key: None,
        alerts_pwa: true,
        acting: sess.acting,
        real_role: &sess.real_role,
        acting_team_name: team_name.as_deref(),
        sidebar_collapsed: sidebar_collapsed_from_headers(&headers),
    };
    no_store_html(
        StatusCode::OK,
        canon_pages::render_push_app_page(
            &state.config.public_assets_dir,
            &state.config.repo_root,
            &prefs,
            &to_page_user(&sess.user),
            &opts,
            push_ready,
        ),
    )
}

pub async fn get_alerts_manifest(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let _sess = match require_admin_sudo(
        &state,
        &ctx,
        &headers,
        "role:Admin",
        "GET /tbox/alerts-app.webmanifest",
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

    let i192 = asset_url(&state.config.public_assets_dir, "alerts-icon-192.png");
    let i512 = asset_url(&state.config.public_assets_dir, "alerts-icon-512.png");
    let manifest = json!({
        "id": "/tbox/alerts-app",
        "name": "모아 관리자 경보",
        "short_name": "모아 경보",
        "description": "관리자 휴대폰으로 모아 경보를 받습니다",
        "lang": "ko",
        "dir": "ltr",
        "start_url": "/tbox/alerts-app",
        "scope": "/tbox/alerts-app",
        "display": "standalone",
        "icons": [
            { "src": i192, "sizes": "192x192", "type": "image/png", "purpose": "any" },
            { "src": i512, "sizes": "512x512", "type": "image/png", "purpose": "any" }
        ]
    });

    let mut res = (StatusCode::OK, manifest.to_string()).into_response();
    res.headers_mut().insert(
        CONTENT_TYPE,
        HeaderValue::from_static("application/manifest+json"),
    );
    res.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    res
}

pub async fn get_alerts_sw(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let _sess = match require_admin_sudo(
        &state,
        &ctx,
        &headers,
        "role:Admin",
        "GET /tbox/alerts-sw.js",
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

    let mut res = (StatusCode::OK, EMBEDDED_ALERTS_SW).into_response();
    res.headers_mut().insert(
        CONTENT_TYPE,
        HeaderValue::from_static("application/javascript; charset=utf-8"),
    );
    res.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    res.headers_mut().insert(
        "service-worker-allowed",
        HeaderValue::from_static("/tbox/alerts-app"),
    );
    res
}

fn truncate_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        s.chars().take(max).collect()
    }
}

pub async fn get_admin_alerts(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let _sess = match require_admin_sudo(
        &state,
        &ctx,
        &headers,
        "role:Admin",
        "GET /api/admin/alerts",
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

    let alert_path = state
        .config
        .audit_log_file
        .parent()
        .unwrap_or_else(|| Path::new("/var/log"))
        .join("alerts.log");

    let mut alerts = Vec::new();
    let mut skipped: usize = 0;
    let mut readable = false;

    if let Ok(file) = std::fs::File::open(&alert_path) {
        readable = true;
        let reader = BufReader::new(file);
        let all_lines: Vec<String> = reader
            .lines()
            .map_while(Result::ok)
            .filter(|l| !l.trim().is_empty())
            .collect();
        let start = all_lines.len().saturating_sub(50);
        for line in &all_lines[start..] {
            let Ok(val) = serde_json::from_str::<serde_json::Value>(line) else {
                skipped += 1;
                continue;
            };
            let (Some(rule), Some(raised_at)) = (
                val.get("rule").and_then(|v| v.as_str()),
                val.get("raised_at").and_then(|v| v.as_str()),
            ) else {
                skipped += 1;
                continue;
            };
            let mut evidence = val
                .get("evidence")
                .and_then(|v| v.as_object())
                .cloned()
                .unwrap_or_default();
            if let Some(cmd) = evidence.get("command").and_then(|v| v.as_str()) {
                evidence.insert(
                    "command".to_string(),
                    serde_json::Value::String(truncate_chars(cmd, 200)),
                );
            }
            let origin = val
                .get("origin")
                .and_then(|v| v.as_str())
                .filter(|o| matches!(*o, "human" | "claude" | "system" | "unknown"));
            let title = val
                .get("title")
                .and_then(|v| v.as_str())
                .map(|t| truncate_chars(t, 300));
            let dispatch = val.get("dispatch").and_then(|v| v.as_str());

            alerts.push(json!({
                "raised_at": raised_at,
                "rule": rule,
                "dispatch": dispatch,
                "evidence": serde_json::Value::Object(evidence),
                "origin": origin,
                "title": title,
            }));
        }
        alerts.reverse();
    }

    (
        StatusCode::OK,
        Json(json!({
            "alerts": alerts,
            "skipped": skipped,
            "readable": readable,
        })),
    )
        .into_response()
}

pub async fn get_push_key(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let _sess = match require_admin_sudo(
        &state,
        &ctx,
        &headers,
        "role:Admin",
        "GET /api/admin/push/key",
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

    let Some(pub_key) = webpush::read_public_key_file(Path::new(webpush::PUBLIC_KEY_FILE)) else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({ "error": "휴대폰 경보가 아직 준비되지 않았습니다" })),
        )
            .into_response();
    };
    (StatusCode::OK, Json(json!({ "public_key": pub_key }))).into_response()
}

pub async fn get_push_subscriptions(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let sess = match require_admin_sudo(
        &state,
        &ctx,
        &headers,
        "role:Admin",
        "GET /api/admin/push/subscriptions",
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

    match state.db.list_user_push_subscriptions(sess.user.id).await {
        Ok(subs) => (StatusCode::OK, Json(json!({ "subscriptions": subs }))).into_response(),
        Err(e) => {
            tracing::error!("list push subscriptions failed: {e}");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": "서버 오류" })),
            )
                .into_response()
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PushKeysPayload {
    pub p256dh: String,
    pub auth: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SubscribePushRequest {
    pub endpoint: String,
    pub keys: PushKeysPayload,
}

pub async fn post_push_subscription(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Json(payload): Json<SubscribePushRequest>,
) -> Response {
    let sess = match require_admin_sudo(
        &state,
        &ctx,
        &headers,
        "role:Admin",
        "POST /api/admin/push/subscriptions",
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

    if webpush::read_public_key_file(Path::new(webpush::PUBLIC_KEY_FILE)).is_none() {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({ "error": "휴대폰 경보가 아직 준비되지 않았습니다" })),
        )
            .into_response();
    }

    let Ok((endpoint, host)) = webpush::check_endpoint(&payload.endpoint) else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "허용되지 않은 푸시 주소입니다" })),
        )
            .into_response();
    };
    let (Ok(p256dh), Ok(auth)) = (
        webpush::b64u_decode(&payload.keys.p256dh),
        webpush::b64u_decode(&payload.keys.auth),
    ) else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "요청 값이 올바르지 않습니다" })),
        )
            .into_response();
    };
    if !webpush::check_subscription_keys(&p256dh, &auth) {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "구독 키 형식이 올바르지 않습니다" })),
        )
            .into_response();
    }

    let current = state
        .db
        .list_user_push_subscriptions(sess.user.id)
        .await
        .unwrap_or_default();
    if current.len() >= MAX_SUBSCRIPTIONS_PER_ADMIN {
        return (
            StatusCode::CONFLICT,
            Json(json!({ "error": "기기는 최대 3대까지 등록할 수 있습니다. 사용하지 않는 기기를 먼저 해지하세요" })),
        )
            .into_response();
    }

    let hint = webpush::device_hint(ctx.user_agent.as_deref());
    match state
        .db
        .upsert_push_subscription(sess.user.id, &endpoint, &host, &p256dh, &auth, &hint)
        .await
    {
        Ok(sub) => {
            let detail = json!({ "host": sub.host, "hint": sub.device_hint });
            let _ = state
                .db
                .insert_audit_log(
                    &AuditInput {
                        request_id: ctx.request_id,
                        actor_id: Some(sess.user.id),
                        actor_name: Some(&sess.user.username),
                        actor_role: Some(&sess.user.role),
                        action: "push.subscribe",
                        target_type: Some("system"),
                        target_id: Some(sub.id),
                        target_name: Some(&sub.device_hint),
                        access_level: None,
                        result: "allow",
                        reason: None,
                        ip: ctx.client_ip.as_deref(),
                        user_agent: ctx.user_agent.as_deref(),
                        detail: Some(&detail),
                        summary: "관리자 경보 푸시 기기 등록",
                    },
                    &state.config.audit_log_file,
                )
                .await;
            (StatusCode::CREATED, Json(json!({ "subscription": sub }))).into_response()
        }
        Err(e) => {
            tracing::error!("upsert push subscription failed: {e}");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": "서버 오류" })),
            )
                .into_response()
        }
    }
}

pub async fn delete_push_subscription(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<i64>,
) -> Response {
    let sess = match require_admin_sudo(
        &state,
        &ctx,
        &headers,
        "role:Admin",
        "DELETE /api/admin/push/subscriptions/{id}",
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

    if id < 1 {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "요청 값이 올바르지 않습니다" })),
        )
            .into_response();
    }

    match state
        .db
        .revoke_user_push_subscription(id, sess.user.id, "user")
        .await
    {
        Ok(true) => {
            let _ = state
                .db
                .insert_audit_log(
                    &AuditInput {
                        request_id: ctx.request_id,
                        actor_id: Some(sess.user.id),
                        actor_name: Some(&sess.user.username),
                        actor_role: Some(&sess.user.role),
                        action: "push.unsubscribe",
                        target_type: Some("system"),
                        target_id: Some(id),
                        target_name: Some("push_subscription"),
                        access_level: None,
                        result: "allow",
                        reason: None,
                        ip: ctx.client_ip.as_deref(),
                        user_agent: ctx.user_agent.as_deref(),
                        detail: None,
                        summary: "관리자 경보 푸시 기기 해지",
                    },
                    &state.config.audit_log_file,
                )
                .await;
            (StatusCode::OK, Json(json!({ "ok": true }))).into_response()
        }
        Ok(false) => (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "대상을 찾을 수 없습니다" })),
        )
            .into_response(),
        Err(e) => {
            tracing::error!("revoke push sub failed: {e}");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": "서버 오류" })),
            )
                .into_response()
        }
    }
}

pub async fn post_push_test(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let sess = match require_admin_sudo(
        &state,
        &ctx,
        &headers,
        "role:Admin",
        "POST /api/admin/push/test",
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

    if webpush::read_public_key_file(Path::new(webpush::PUBLIC_KEY_FILE)).is_none() {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({ "error": "휴대폰 경보가 아직 준비되지 않았습니다" })),
        )
            .into_response();
    }

    let subs = state
        .db
        .list_user_push_subscriptions(sess.user.id)
        .await
        .unwrap_or_default();
    if subs.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "먼저 알림 받을 기기를 등록하세요" })),
        )
            .into_response();
    }

    match state.db.enqueue_push_outbox(sess.user.id).await {
        Ok(outbox_id) => {
            let detail = json!({ "outbox_id": outbox_id });
            let _ = state
                .db
                .insert_audit_log(
                    &AuditInput {
                        request_id: ctx.request_id,
                        actor_id: Some(sess.user.id),
                        actor_name: Some(&sess.user.username),
                        actor_role: Some(&sess.user.role),
                        action: "push.test",
                        target_type: Some("system"),
                        target_id: Some(outbox_id),
                        target_name: Some("alert_push_outbox"),
                        access_level: None,
                        result: "allow",
                        reason: None,
                        ip: ctx.client_ip.as_deref(),
                        user_agent: ctx.user_agent.as_deref(),
                        detail: Some(&detail),
                        summary: "관리자 시험 푸시 알림 예약",
                    },
                    &state.config.audit_log_file,
                )
                .await;
            (StatusCode::ACCEPTED, Json(json!({ "queued": true }))).into_response()
        }
        Err(e) => {
            tracing::error!("enqueue push outbox failed: {e}");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": "서버 오류" })),
            )
                .into_response()
        }
    }
}

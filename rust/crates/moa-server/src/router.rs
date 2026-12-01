use std::collections::HashMap;

use axum::extract::{DefaultBodyLimit, Query, State};
use axum::http::{header::CACHE_CONTROL, HeaderMap, HeaderValue, StatusCode, Uri};
use axum::middleware;
use axum::response::{Html, IntoResponse, Json, Redirect, Response};
use axum::routing::{delete, get, patch, post};
use axum::Router;
use chrono::Utc;
use moa_core::authz::can_admin;
use moa_core::AppConfig;
use moa_db::{Database, HealthState};
use moa_web::pages::{self, PageUser};
use serde::Serialize;
use tower_http::compression::CompressionLayer;
use tower_http::limit::RequestBodyLimitLayer;
use tower_http::services::ServeDir;

use crate::auth_handlers;
use crate::files_handlers;
use crate::middleware::{parse_design_prefs, resolve_session, security_headers};

#[derive(Clone)]
pub struct AppState {
    pub config: AppConfig,
    pub db: Database,
}

#[derive(Serialize)]
struct HealthOk<'a> {
    status: &'a str,
    db: &'a str,
    time: String,
}

#[derive(Serialize)]
struct HealthFail<'a> {
    status: &'a str,
    db: &'a str,
}

#[derive(Serialize)]
struct TimeResponse {
    unix: i64,
    step: u64,
}

#[derive(Serialize)]
struct ErrorBody<'a> {
    error: &'a str,
}

pub fn build_router(state: AppState) -> Router {
    let rust_assets_service = ServeDir::new(&state.config.assets_dir);
    let public_assets_service = ServeDir::new(&state.config.public_assets_dir);

    Router::new()
        .route("/favicon.ico", get(favicon_redirect))
        .route("/", get(launcher_page))
        .route("/tbox", get(files_page))
        .route("/tbox/", get(files_page))
        .route("/tbox/login", get(login_page))
        .route("/tbox/settings", get(settings_page))
        .route("/tbox/activity", get(activity_page))
        .route("/tbox/api/health", get(health_check))
        .route("/api/health", get(health_check))
        .route("/tbox/api/time", get(time_check))
        .route("/api/time", get(time_check))
        .route("/tbox/api/login", post(auth_handlers::post_login))
        .route("/api/login", post(auth_handlers::post_login))
        .route("/tbox/api/logout", post(auth_handlers::post_logout))
        .route("/api/logout", post(auth_handlers::post_logout))
        .route("/tbox/api/me", get(auth_handlers::get_me))
        .route("/api/me", get(auth_handlers::get_me))
        .route("/tbox/api/me/password", post(auth_handlers::post_change_password))
        .route("/api/me/password", post(auth_handlers::post_change_password))
        .route("/tbox/api/me/mfa/enroll", post(auth_handlers::post_mfa_enroll))
        .route("/api/me/mfa/enroll", post(auth_handlers::post_mfa_enroll))
        .route("/tbox/api/me/mfa/confirm", post(auth_handlers::post_mfa_confirm))
        .route("/api/me/mfa/confirm", post(auth_handlers::post_mfa_confirm))
        .route("/tbox/api/me/mfa/disable", post(auth_handlers::post_mfa_disable))
        .route("/api/me/mfa/disable", post(auth_handlers::post_mfa_disable))
        .route("/tbox/api/me/settings", patch(auth_handlers::patch_me_settings))
        .route("/api/me/settings", patch(auth_handlers::patch_me_settings))
        .route("/tbox/api/activity", get(auth_handlers::get_activity))
        .route("/api/activity", get(auth_handlers::get_activity))
        .route("/tbox/api/teams", get(files_handlers::get_teams))
        .route("/api/teams", get(files_handlers::get_teams))
        .route("/tbox/api/folders", get(files_handlers::get_folders).post(files_handlers::post_folder))
        .route("/api/folders", get(files_handlers::get_folders).post(files_handlers::post_folder))
        .route("/tbox/api/folders/{id}", patch(files_handlers::patch_folder).delete(files_handlers::delete_folder))
        .route("/api/folders/{id}", patch(files_handlers::patch_folder).delete(files_handlers::delete_folder))
        .route("/tbox/api/files", get(files_handlers::get_files).post(files_handlers::post_upload_file))
        .route("/api/files", get(files_handlers::get_files).post(files_handlers::post_upload_file))
        .route("/tbox/api/files/trash", get(files_handlers::get_trash))
        .route("/api/files/trash", get(files_handlers::get_trash))
        .route("/tbox/api/files/{id}", patch(files_handlers::patch_file).delete(files_handlers::delete_file))
        .route("/api/files/{id}", patch(files_handlers::patch_file).delete(files_handlers::delete_file))
        .route("/tbox/api/files/{id}/restore", post(files_handlers::post_restore_file))
        .route("/api/files/{id}/restore", post(files_handlers::post_restore_file))
        .route("/tbox/api/files/{id}/download", get(files_handlers::get_file_download))
        .route("/api/files/{id}/download", get(files_handlers::get_file_download))
        .route("/tbox/api/files/{id}/preview", get(files_handlers::get_file_preview))
        .route("/api/files/{id}/preview", get(files_handlers::get_file_preview))
        .route("/tbox/api/files/{id}/preview/raw", get(files_handlers::get_file_preview_raw))
        .route("/api/files/{id}/preview/raw", get(files_handlers::get_file_preview_raw))
        .route("/tbox/api/files/{id}/share", post(files_handlers::post_create_share))
        .route("/api/files/{id}/share", post(files_handlers::post_create_share))
        .route("/tbox/api/files/{id}/shares", get(files_handlers::get_file_shares))
        .route("/api/files/{id}/shares", get(files_handlers::get_file_shares))
        .route("/tbox/api/shares", get(files_handlers::get_shares))
        .route("/api/shares", get(files_handlers::get_shares))
        .route("/tbox/api/shares/{id}/revoke", post(files_handlers::post_revoke_share))
        .route("/api/shares/{id}/revoke", post(files_handlers::post_revoke_share))
        .route("/tbox/api/shares/{id}", delete(files_handlers::post_revoke_share))
        .route("/api/shares/{id}", delete(files_handlers::post_revoke_share))
        .route("/s/{token}", get(files_handlers::get_share_download))
        .route("/tbox/s/{token}", get(files_handlers::get_share_download))
        .route("/community/whiteboard-relay", get(whiteboard_reserved))
        .nest_service("/tbox/assets/rust", rust_assets_service)
        .nest_service("/tbox/assets", public_assets_service)
        .fallback(not_found_fallback)
        .layer(middleware::from_fn_with_state(state.clone(), security_headers))
        .layer(CompressionLayer::new())
        .layer(DefaultBodyLimit::max(101 * 1024 * 1024))
        .layer(RequestBodyLimitLayer::new(101 * 1024 * 1024))
        .with_state(state)
}

fn to_page_user(u: &moa_db::models::UserRow) -> PageUser {
    PageUser {
        username: u.username.clone(),
        display_name: u.display_name.clone(),
        role: u.role.clone(),
        mfa_enabled: u.mfa_enabled,
        high_contrast: u.high_contrast,
        can_admin: can_admin(&u.role),
    }
}

async fn launcher_page(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Some(sess) = resolve_session(&state, &headers).await {
        let prefs = parse_design_prefs(&headers, sess.user.high_contrast);
        let (file_count, folder_count) = state
            .db
            .count_visible_files_summary()
            .await
            .unwrap_or((0, 0));
        let html = pages::render_authenticated_home(
            &prefs,
            &to_page_user(&sess.user),
            file_count,
            folder_count,
        );
        return no_store_html(StatusCode::OK, html);
    }
    let prefs = parse_design_prefs(&headers, false);
    no_store_html(StatusCode::OK, pages::render_public_landing(&prefs))
}

async fn login_page(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    if resolve_session(&state, &headers).await.is_some() {
        return Redirect::to("/").into_response();
    }
    let next_path = q
        .get("to")
        .map(String::as_str)
        .map(|s| match s {
            "tbox" => "/tbox/",
            "home" => "/",
            other if other.starts_with('/') && !other.starts_with("//") => other,
            _ => "/",
        });
    let prefs = parse_design_prefs(&headers, false);
    no_store_html(StatusCode::OK, pages::render_login_page(&prefs, next_path))
}

async fn files_page(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let Some(sess) = resolve_session(&state, &headers).await else {
        return Redirect::to("/tbox/login?to=tbox").into_response();
    };
    let prefs = parse_design_prefs(&headers, sess.user.high_contrast);
    let can_upload = state
        .db
        .list_permissions(&sess.user.role)
        .await
        .map(|rows| rows.into_iter().any(|p| p.can_upload))
        .unwrap_or(false);
    no_store_html(
        StatusCode::OK,
        pages::render_files_page(&prefs, &to_page_user(&sess.user), can_upload),
    )
}

async fn settings_page(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let Some(sess) = resolve_session(&state, &headers).await else {
        return Redirect::to("/tbox/login?to=/tbox/settings").into_response();
    };
    let prefs = parse_design_prefs(&headers, sess.user.high_contrast);
    no_store_html(
        StatusCode::OK,
        pages::render_settings_page(&prefs, &to_page_user(&sess.user)),
    )
}

async fn activity_page(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let Some(sess) = resolve_session(&state, &headers).await else {
        return Redirect::to("/tbox/login?to=/tbox/activity").into_response();
    };
    let prefs = parse_design_prefs(&headers, sess.user.high_contrast);
    no_store_html(
        StatusCode::OK,
        pages::render_activity_page(&prefs, &to_page_user(&sess.user)),
    )
}

async fn health_check(State(state): State<AppState>) -> Response {
    match state.db.check_health().await {
        HealthState::Ok => {
            let body = HealthOk {
                status: "ok",
                db: "ok",
                time: Utc::now().to_rfc3339(),
            };
            (StatusCode::OK, Json(body)).into_response()
        }
        HealthState::ConnectFailed => {
            tracing::error!("health check failed: db connect_failed");
            (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(HealthFail {
                    status: "fail",
                    db: "connect_failed",
                }),
            )
                .into_response()
        }
        HealthState::QueryFailed => {
            tracing::error!("health check failed: db query_failed");
            (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(HealthFail {
                    status: "fail",
                    db: "query_failed",
                }),
            )
                .into_response()
        }
    }
}

async fn time_check() -> Json<TimeResponse> {
    Json(TimeResponse {
        unix: Utc::now().timestamp(),
        step: 30,
    })
}

async fn whiteboard_reserved() -> (StatusCode, Json<ErrorBody<'static>>) {
    (
        StatusCode::NOT_IMPLEMENTED,
        Json(ErrorBody {
            error: "회의 그림판 중계기는 M4 단계에서 활성화됩니다",
        }),
    )
}

async fn favicon_redirect() -> Response {
    Redirect::permanent("/tbox/assets/moa-favicon.svg").into_response()
}

async fn not_found_fallback(headers: HeaderMap, uri: Uri) -> Response {
    let p = uri.path();
    if p.starts_with("/api/") || p.starts_with("/tbox/api/") || p.starts_with("/community/api/") {
        return (
            StatusCode::NOT_FOUND,
            Json(ErrorBody {
                error: "찾을 수 없습니다",
            }),
        )
            .into_response();
    }
    let prefs = parse_design_prefs(&headers, false);
    no_store_html(StatusCode::NOT_FOUND, pages::render_not_found_page(&prefs))
}

fn no_store_html(status: StatusCode, body: String) -> Response {
    let mut res = (status, Html(body)).into_response();
    res.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    res
}

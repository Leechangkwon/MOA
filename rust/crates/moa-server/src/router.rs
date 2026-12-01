use std::collections::HashMap;
use std::sync::Arc;

use axum::extract::{DefaultBodyLimit, Extension, Query, State};
use axum::http::{header::CACHE_CONTROL, HeaderMap, HeaderValue, StatusCode, Uri};
use axum::middleware;
use axum::response::{Html, IntoResponse, Json, Redirect, Response};
use axum::routing::{any, delete, get, patch, post};
use axum::Router;
use chrono::Utc;
use moa_core::authz::{can_admin, next_forced_step};
use moa_core::AppConfig;
use moa_db::{Database, HealthState};
use moa_web::pages::{self, PageUser};
use serde::Serialize;
use tower_http::compression::CompressionLayer;
use tower_http::limit::RequestBodyLimitLayer;
use tower_http::services::ServeDir;

use crate::admin_handlers;
use crate::auth_handlers;
use crate::files_handlers;
use crate::legal_handlers;
use crate::middleware::{check_forced_gate, parse_design_prefs, resolve_session, security_headers, RequestContext};
use crate::token_handlers;
use crate::upstream_proxy;
use crate::whiteboard_relay::{self, RelayHub};

#[derive(Clone)]
pub struct AppState {
    pub config: AppConfig,
    pub db: Database,
    pub relay_hub: Arc<RelayHub>,
    pub upstream_client: reqwest::Client,
}

impl AppState {
    pub fn new(config: AppConfig, db: Database) -> Self {
        Self {
            config,
            db,
            relay_hub: Arc::new(RelayHub::new()),
            upstream_client: upstream_proxy::build_upstream_client(),
        }
    }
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
        .route("/", get(root_or_launcher))
        .route("/privacy", get(legal_handlers::redirect_privacy))
        .route("/terms", get(legal_handlers::redirect_terms))
        .route("/tbox/privacy", get(legal_handlers::get_privacy))
        .route("/tbox/terms", get(legal_handlers::get_terms))
        .route("/app.webmanifest", get(legal_handlers::get_webmanifest))
        .route("/tbox/app.webmanifest", get(legal_handlers::get_webmanifest))
        .route("/tbox", get(files_page))
        .route("/tbox/", get(files_page))
        .route("/tbox/login", get(login_page))
        .route("/tbox/settings", get(settings_page))
        .route("/tbox/activity", get(activity_page))
        .route("/tbox/reauth", get(admin_handlers::reauth_page))
        .route("/reauth", get(admin_handlers::reauth_page))
        .route("/tbox/admin", get(admin_handlers::admin_page))
        .route("/admin", get(admin_handlers::admin_page))
        .route("/tbox/users", get(admin_handlers::users_page))
        .route("/users", get(admin_handlers::users_page))
        .route("/tbox/org", get(admin_handlers::org_page))
        .route("/org", get(admin_handlers::org_page))
        .route("/tbox/admin/permissions", get(admin_handlers::admin_permissions_page))
        .route("/admin/permissions", get(admin_handlers::admin_permissions_page))
        .route("/tbox/audit", get(admin_handlers::audit_page))
        .route("/audit", get(admin_handlers::audit_page))
        .route("/tbox/api/me/reauth", post(admin_handlers::post_reauth))
        .route("/api/me/reauth", post(admin_handlers::post_reauth))
        .route("/tbox/api/admin/shares", get(admin_handlers::get_admin_shares))
        .route("/api/admin/shares", get(admin_handlers::get_admin_shares))
        .route("/tbox/api/users", get(admin_handlers::get_users).post(admin_handlers::post_create_user))
        .route("/api/users", get(admin_handlers::get_users).post(admin_handlers::post_create_user))
        .route("/tbox/api/users/{id}", patch(admin_handlers::patch_user))
        .route("/api/users/{id}", patch(admin_handlers::patch_user))
        .route("/tbox/api/users/{id}/password/reset", post(admin_handlers::post_reset_user_password))
        .route("/api/users/{id}/password/reset", post(admin_handlers::post_reset_user_password))
        .route("/tbox/api/users/{id}/mfa/reset", post(admin_handlers::post_reset_user_mfa))
        .route("/api/users/{id}/mfa/reset", post(admin_handlers::post_reset_user_mfa))
        .route("/tbox/api/org/teams", get(admin_handlers::get_org_teams).post(admin_handlers::post_create_team))
        .route("/api/org/teams", get(admin_handlers::get_org_teams).post(admin_handlers::post_create_team))
        .route("/tbox/api/org/teams/{id}", patch(admin_handlers::patch_team))
        .route("/api/org/teams/{id}", patch(admin_handlers::patch_team))
        .route("/tbox/api/org/teams/{id}/members", get(admin_handlers::get_team_members))
        .route("/api/org/teams/{id}/members", get(admin_handlers::get_team_members))
        .route("/tbox/api/org/permissions", get(admin_handlers::get_org_permissions))
        .route("/api/org/permissions", get(admin_handlers::get_org_permissions))
        .route(
            "/tbox/api/admin/permissions",
            get(admin_handlers::get_admin_permissions).patch(admin_handlers::patch_admin_permissions),
        )
        .route(
            "/api/admin/permissions",
            get(admin_handlers::get_admin_permissions).patch(admin_handlers::patch_admin_permissions),
        )
        .route("/tbox/api/audit", get(admin_handlers::get_audit))
        .route("/api/audit", get(admin_handlers::get_audit))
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
        .route("/tbox/api/whoami", get(token_handlers::get_whoami))
        .route("/api/whoami", get(token_handlers::get_whoami))
        .route(
            "/tbox/api/me/api-tokens",
            get(token_handlers::get_me_api_tokens).post(token_handlers::post_me_api_token),
        )
        .route(
            "/api/me/api-tokens",
            get(token_handlers::get_me_api_tokens).post(token_handlers::post_me_api_token),
        )
        .route(
            "/tbox/api/me/api-tokens/{id}",
            delete(token_handlers::revoke_me_api_token),
        )
        .route(
            "/api/me/api-tokens/{id}",
            delete(token_handlers::revoke_me_api_token),
        )
        .route(
            "/tbox/api/me/api-tokens/{id}/revoke",
            post(token_handlers::revoke_me_api_token),
        )
        .route(
            "/api/me/api-tokens/{id}/revoke",
            post(token_handlers::revoke_me_api_token),
        )
        .route(
            "/tbox/api/users/{id}/api-tokens",
            get(token_handlers::get_user_api_tokens),
        )
        .route(
            "/api/users/{id}/api-tokens",
            get(token_handlers::get_user_api_tokens),
        )
        .route(
            "/tbox/api/users/{id}/api-tokens/{tid}",
            delete(token_handlers::revoke_user_api_token),
        )
        .route(
            "/api/users/{id}/api-tokens/{tid}",
            delete(token_handlers::revoke_user_api_token),
        )
        .route(
            "/tbox/api/users/{id}/api-tokens/{tid}/revoke",
            post(token_handlers::revoke_user_api_token),
        )
        .route(
            "/api/users/{id}/api-tokens/{tid}/revoke",
            post(token_handlers::revoke_user_api_token),
        )
        .route("/tbox/api/activity", get(auth_handlers::get_activity))
        .route("/api/activity", get(auth_handlers::get_activity))
        .route("/tbox/api/me/activity", get(auth_handlers::get_activity))
        .route("/api/me/activity", get(auth_handlers::get_activity))
        .route("/tbox/api/teams", get(files_handlers::get_teams))
        .route("/api/teams", get(files_handlers::get_teams))
        .route("/tbox/api/folders", get(files_handlers::get_folders).post(files_handlers::post_folder))
        .route("/api/folders", get(files_handlers::get_folders).post(files_handlers::post_folder))
        .route("/tbox/api/folders/favorites", any(upstream_proxy::proxy_to_upstream))
        .route("/api/folders/favorites", any(upstream_proxy::proxy_to_upstream))
        .route("/tbox/api/folders/{id}", patch(files_handlers::patch_folder).delete(files_handlers::delete_folder))
        .route("/api/folders/{id}", patch(files_handlers::patch_folder).delete(files_handlers::delete_folder))
        .route("/tbox/api/files", get(files_handlers::get_files).post(files_handlers::post_upload_file))
        .route("/api/files", get(files_handlers::get_files).post(files_handlers::post_upload_file))
        .route("/tbox/api/files/fetch", any(upstream_proxy::proxy_to_upstream))
        .route("/api/files/fetch", any(upstream_proxy::proxy_to_upstream))
        .route("/tbox/api/files/favorites", any(upstream_proxy::proxy_to_upstream))
        .route("/api/files/favorites", any(upstream_proxy::proxy_to_upstream))
        .route("/tbox/api/files/recent", any(upstream_proxy::proxy_to_upstream))
        .route("/api/files/recent", any(upstream_proxy::proxy_to_upstream))
        .route("/tbox/api/files/zip", any(upstream_proxy::proxy_to_upstream))
        .route("/api/files/zip", any(upstream_proxy::proxy_to_upstream))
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
        .route("/tbox/api/me/shares", get(files_handlers::get_shares))
        .route("/api/me/shares", get(files_handlers::get_shares))
        .route("/tbox/api/shares/{id}/revoke", post(files_handlers::post_revoke_share))
        .route("/api/shares/{id}/revoke", post(files_handlers::post_revoke_share))
        .route("/tbox/api/shares/{id}", delete(files_handlers::post_revoke_share))
        .route("/api/shares/{id}", delete(files_handlers::post_revoke_share))
        .route("/s/{token}", get(files_handlers::get_share_download))
        .route("/tbox/s/{token}", get(files_handlers::get_share_download))
        .route("/community/whiteboard-relay", get(whiteboard_relay::whiteboard_relay_ws))
        .nest_service("/tbox/assets/rust", rust_assets_service)
        .nest_service("/tbox/assets", public_assets_service)
        .fallback(upstream_or_not_found)
        .layer(middleware::from_fn_with_state(state.clone(), security_headers))
        .layer(CompressionLayer::new())
        .layer(DefaultBodyLimit::max(101 * 1024 * 1024))
        .layer(RequestBodyLimitLayer::new(101 * 1024 * 1024))
        .with_state(state)
}

pub fn to_page_user(u: &moa_db::models::UserRow) -> PageUser {
    PageUser {
        username: u.username.clone(),
        display_name: u.display_name.clone(),
        role: u.role.clone(),
        mfa_enabled: u.mfa_enabled,
        high_contrast: u.high_contrast,
        can_admin: can_admin(&u.role),
    }
}

async fn root_or_launcher(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    req: axum::extract::Request,
) -> Response {
    if state.config.upstream_url.is_some() {
        return upstream_proxy::proxy_to_upstream(State(state), Extension(ctx), req).await;
    }
    let headers = req.headers().clone();
    launcher_page(State(state), Extension(ctx), headers).await
}

async fn launcher_page(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    if let Some(sess) = resolve_session(&state, &headers).await {
        if let Some(blocked) = check_forced_gate(&state, &ctx, &sess, "GET /", true, false).await {
            return blocked;
        }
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

async fn files_page(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let Some(sess) = resolve_session(&state, &headers).await else {
        return Redirect::to("/tbox/login?to=tbox").into_response();
    };
    if let Some(blocked) = check_forced_gate(&state, &ctx, &sess, "GET /tbox/", true, false).await {
        return blocked;
    }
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
    let forced_step = next_forced_step(
        &sess.user.role,
        sess.user.must_change_password,
        sess.user.mfa_enabled,
        sess.user.mfa_recovery_required,
    );
    let prefs = parse_design_prefs(&headers, sess.user.high_contrast);
    no_store_html(
        StatusCode::OK,
        pages::render_settings_page(&prefs, &to_page_user(&sess.user), forced_step),
    )
}

async fn activity_page(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let Some(sess) = resolve_session(&state, &headers).await else {
        return Redirect::to("/tbox/login?to=/tbox/activity").into_response();
    };
    if let Some(blocked) =
        check_forced_gate(&state, &ctx, &sess, "GET /tbox/activity", true, false).await
    {
        return blocked;
    }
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

async fn favicon_redirect() -> Response {
    Redirect::permanent("/tbox/assets/moa-favicon.svg").into_response()
}

async fn upstream_or_not_found(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    req: axum::extract::Request,
) -> Response {
    if state.config.upstream_url.is_some() {
        return upstream_proxy::proxy_to_upstream(State(state), Extension(ctx), req).await;
    }
    let headers = req.headers().clone();
    let uri = req.uri().clone();
    not_found_fallback(headers, uri).await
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

pub fn no_store_html(status: StatusCode, body: String) -> Response {
    let mut res = (status, Html(body)).into_response();
    res.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    res
}

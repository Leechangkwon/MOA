use std::collections::HashMap;
use std::sync::Arc;

use axum::extract::{DefaultBodyLimit, Extension, Query, State};
use axum::http::{header::CACHE_CONTROL, HeaderMap, HeaderValue, StatusCode, Uri};
use axum::middleware;
use axum::response::{Html, IntoResponse, Json, Redirect, Response};
use axum::routing::{any, delete, get, patch, post, put};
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

use crate::access_handlers;
use crate::admin_handlers;
use crate::assistant_handlers;
use crate::atlas_handlers;
use crate::auth_handlers;
use crate::client_handlers;
use crate::collector_handlers;
use crate::consent_handlers;
use crate::erp_proxy;
use crate::files_extra_handlers;
use crate::files_handlers;
use crate::fpa_handlers;
use crate::legal_handlers;
use crate::member_handlers;
use crate::messenger_handlers;
use crate::mhub_handlers;
use crate::ops::OpsStore;
use crate::ops_handlers;
use crate::middleware::{
    check_consent_gate, check_forced_gate, parse_design_prefs, redirect_found, resolve_session,
    resolve_session_with_ip, security_headers, sidebar_collapsed_from_headers, RequestContext,
};
use crate::passkey_handlers;
use crate::product_spaces_handlers;
use crate::programs_handlers;
use crate::push_handlers;
use crate::review_handlers;
use crate::sql_handlers;
use crate::token_handlers;
use crate::whiteboard_relay::{self, RelayHub};
use crate::wiki_handlers;
use moa_web::{canon_pages, shell::ShellOptions};

#[derive(Clone)]
pub struct AppState {
    pub config: AppConfig,
    pub db: Database,
    pub relay_hub: Arc<RelayHub>,
    pub erp_http: reqwest::Client,
    pub ops_store: Arc<OpsStore>,
}

impl AppState {
    pub fn new(config: AppConfig, db: Database) -> Self {
        Self {
            config,
            db,
            relay_hub: Arc::new(RelayHub::new()),
            erp_http: erp_proxy::build_erp_http_client(),
            ops_store: Arc::new(OpsStore::new()),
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
        .route("/", get(product_spaces_handlers::launcher_page))
        .route("/privacy", get(legal_handlers::redirect_privacy))
        .route("/terms", get(legal_handlers::redirect_terms))
        .route("/tbox/privacy", get(legal_handlers::get_privacy))
        .route("/tbox/terms", get(legal_handlers::get_terms))
        .route("/app.webmanifest", get(legal_handlers::get_webmanifest))
        .route("/tbox/app.webmanifest", get(legal_handlers::get_webmanifest))
        .route("/tbox", get(files_page))
        .route("/tbox/", get(files_page))
        .route("/tbox/login", get(login_page))
        .route("/login", get(login_page))
        .route("/tbox/settings", get(settings_page))
        .route("/settings", get(settings_page))
        .route("/tbox/activity", get(activity_page))
        .route("/activity", get(activity_page))
        .route("/tbox/trash", get(files_extra_handlers::trash_page))
        .route("/trash", get(files_extra_handlers::trash_page))
        .route("/tbox/admin/fetch-hosts", get(files_extra_handlers::admin_fetch_hosts_page))
        .route("/admin/fetch-hosts", get(files_extra_handlers::admin_fetch_hosts_page))
        .route("/tbox/api/fetch-hosts", get(files_extra_handlers::get_fetch_hosts).post(files_extra_handlers::post_fetch_hosts))
        .route("/api/fetch-hosts", get(files_extra_handlers::get_fetch_hosts).post(files_extra_handlers::post_fetch_hosts))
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
        .route("/tbox/admin/servers", get(ops_handlers::admin_servers_page))
        .route("/admin/servers", get(ops_handlers::admin_servers_page))
        .route("/tbox/api/admin/ops/overview", get(ops_handlers::get_ops_overview))
        .route("/api/admin/ops/overview", get(ops_handlers::get_ops_overview))
        .route("/tbox/api/admin/ops/servers/{id}", get(ops_handlers::get_ops_server_detail))
        .route("/api/admin/ops/servers/{id}", get(ops_handlers::get_ops_server_detail))
        .route("/tbox/api/admin/ops/security", get(ops_handlers::get_ops_security))
        .route("/api/admin/ops/security", get(ops_handlers::get_ops_security))
        .route("/tbox/api/admin/ops/security/ack", post(ops_handlers::post_ops_security_ack))
        .route("/api/admin/ops/security/ack", post(ops_handlers::post_ops_security_ack))
        .route("/tbox/api/admin/ops/jobs", get(ops_handlers::get_ops_jobs))
        .route("/api/admin/ops/jobs", get(ops_handlers::get_ops_jobs))
        .route("/tbox/api/admin/ops/jobs/{id}", get(ops_handlers::get_ops_job_detail))
        .route("/api/admin/ops/jobs/{id}", get(ops_handlers::get_ops_job_detail))
        .route("/tbox/api/admin/ops/actions", post(ops_handlers::post_ops_action))
        .route("/api/admin/ops/actions", post(ops_handlers::post_ops_action))
        .route("/tbox/api/admin/ops/watchdog", get(ops_handlers::get_ops_watchdog))
        .route("/api/admin/ops/watchdog", get(ops_handlers::get_ops_watchdog))
        .route("/tbox/api/admin/ops/watchdog/read", post(ops_handlers::post_ops_watchdog_read))
        .route("/api/admin/ops/watchdog/read", post(ops_handlers::post_ops_watchdog_read))
        .route("/tbox/api/admin/ops/watchdog/test", post(ops_handlers::post_ops_watchdog_test))
        .route("/api/admin/ops/watchdog/test", post(ops_handlers::post_ops_watchdog_test))
        .route("/tbox/api/ops/watchdog/events", post(ops_handlers::post_watchdog_event))
        .route("/api/ops/watchdog/events", post(ops_handlers::post_watchdog_event))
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
        .route("/tbox/api/login/passkey/options", post(passkey_handlers::post_passkey_login_options))
        .route("/api/login/passkey/options", post(passkey_handlers::post_passkey_login_options))
        .route("/tbox/api/login/passkey", post(passkey_handlers::post_passkey_login))
        .route("/api/login/passkey", post(passkey_handlers::post_passkey_login))
        .route("/tbox/api/logout", post(auth_handlers::post_logout))
        .route("/api/logout", post(auth_handlers::post_logout))
        .route("/tbox/api/me", get(auth_handlers::get_me))
        .route("/api/me", get(auth_handlers::get_me))
        .route("/tbox/api/me/act", post(auth_handlers::post_act_start).delete(auth_handlers::delete_act_stop))
        .route("/api/me/act", post(auth_handlers::post_act_start).delete(auth_handlers::delete_act_stop))
        .route("/tbox/api/me/consents", get(consent_handlers::get_me_consents).post(consent_handlers::post_me_consents))
        .route("/api/me/consents", get(consent_handlers::get_me_consents).post(consent_handlers::post_me_consents))
        .route("/tbox/api/me/delete-request", get(consent_handlers::get_me_delete_request).post(consent_handlers::post_me_delete_request))
        .route("/api/me/delete-request", get(consent_handlers::get_me_delete_request).post(consent_handlers::post_me_delete_request))
        .route("/tbox/consent", get(consent_handlers::consent_page))
        .route("/consent", get(consent_handlers::consent_page))
        .route("/tbox/api/admin/deletion-requests", get(consent_handlers::get_admin_deletion_requests))
        .route("/api/admin/deletion-requests", get(consent_handlers::get_admin_deletion_requests))
        .route("/tbox/api/admin/deletion-requests/{id}", post(consent_handlers::post_admin_deletion_process))
        .route("/api/admin/deletion-requests/{id}", post(consent_handlers::post_admin_deletion_process))
        .route("/tbox/api/me/passkeys", get(passkey_handlers::get_me_passkeys).post(passkey_handlers::post_me_passkeys))
        .route("/api/me/passkeys", get(passkey_handlers::get_me_passkeys).post(passkey_handlers::post_me_passkeys))
        .route("/tbox/api/me/passkeys/options", post(passkey_handlers::post_me_passkeys_options))
        .route("/api/me/passkeys/options", post(passkey_handlers::post_me_passkeys_options))
        .route("/tbox/api/me/passkeys/{id}", delete(passkey_handlers::delete_me_passkey))
        .route("/api/me/passkeys/{id}", delete(passkey_handlers::delete_me_passkey))
        .route("/tbox/api/me/reauth/passkey/options", post(passkey_handlers::post_reauth_passkey_options))
        .route("/api/me/reauth/passkey/options", post(passkey_handlers::post_reauth_passkey_options))
        .route("/tbox/api/me/reauth/passkey", post(passkey_handlers::post_reauth_passkey))
        .route("/api/me/reauth/passkey", post(passkey_handlers::post_reauth_passkey))
        .route("/tbox/api/me/session-link", post(token_handlers::post_me_session_link))
        .route("/api/me/session-link", post(token_handlers::post_me_session_link))
        .route("/tbox/session/open", get(token_handlers::get_session_open))
        .route("/session/open", get(token_handlers::get_session_open))
        .route("/tbox/wiki", get(wiki_handlers::wiki_books_page))
        .route("/tbox/wiki/{book_or_slug}", get(wiki_handlers::wiki_book_or_legacy_page))
        .route("/tbox/wiki/{book}/{slug}", get(wiki_handlers::wiki_article_page))
        .route("/wiki", get(wiki_handlers::legacy_wiki_root_redirect))
        .route("/wiki/{book_or_slug}", get(wiki_handlers::legacy_wiki_one_redirect))
        .route("/wiki/{book}/{slug}", get(wiki_handlers::legacy_wiki_two_redirect))
        .route("/tbox/alerts-app", get(push_handlers::get_alerts_app_page))
        .route("/alerts-app", get(push_handlers::get_alerts_app_page))
        .route("/tbox/alerts-app.webmanifest", get(push_handlers::get_alerts_manifest))
        .route("/alerts-app.webmanifest", get(push_handlers::get_alerts_manifest))
        .route("/tbox/alerts-sw.js", get(push_handlers::get_alerts_sw))
        .route("/alerts-sw.js", get(push_handlers::get_alerts_sw))
        .route("/tbox/api/admin/alerts", get(push_handlers::get_admin_alerts))
        .route("/api/admin/alerts", get(push_handlers::get_admin_alerts))
        .route("/tbox/api/admin/push/key", get(push_handlers::get_push_key))
        .route("/api/admin/push/key", get(push_handlers::get_push_key))
        .route("/tbox/api/admin/push/subscriptions", get(push_handlers::get_push_subscriptions).post(push_handlers::post_push_subscription))
        .route("/api/admin/push/subscriptions", get(push_handlers::get_push_subscriptions).post(push_handlers::post_push_subscription))
        .route("/tbox/api/admin/push/subscriptions/{id}", delete(push_handlers::delete_push_subscription))
        .route("/api/admin/push/subscriptions/{id}", delete(push_handlers::delete_push_subscription))
        .route("/tbox/api/admin/push/test", post(push_handlers::post_push_test))
        .route("/api/admin/push/test", post(push_handlers::post_push_test))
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
        .route("/tbox/api/folders/favorites", get(files_extra_handlers::get_folder_favorites))
        .route("/api/folders/favorites", get(files_extra_handlers::get_folder_favorites))
        .route("/tbox/api/folders/{id}/favorite", put(files_extra_handlers::put_folder_favorite).delete(files_extra_handlers::delete_folder_favorite))
        .route("/api/folders/{id}/favorite", put(files_extra_handlers::put_folder_favorite).delete(files_extra_handlers::delete_folder_favorite))
        .route("/tbox/api/folders/{id}/grants", get(access_handlers::get_folder_grants).post(access_handlers::post_folder_grant))
        .route("/api/folders/{id}/grants", get(access_handlers::get_folder_grants).post(access_handlers::post_folder_grant))
        .route("/tbox/api/folders/{id}/grants/{uid}", delete(access_handlers::delete_folder_grant))
        .route("/api/folders/{id}/grants/{uid}", delete(access_handlers::delete_folder_grant))
        .route("/tbox/api/folders/{id}", patch(files_handlers::patch_folder).delete(files_handlers::delete_folder))
        .route("/api/folders/{id}", patch(files_handlers::patch_folder).delete(files_handlers::delete_folder))
        .route("/tbox/api/files", get(files_handlers::get_files).post(files_handlers::post_upload_file))
        .route("/api/files", get(files_handlers::get_files).post(files_handlers::post_upload_file))
        .route("/tbox/api/upload", post(files_handlers::post_api_upload))
        .route("/api/upload", post(files_handlers::post_api_upload))
        .route("/tbox/api/files/fetch", post(files_extra_handlers::post_files_fetch))
        .route("/api/files/fetch", post(files_extra_handlers::post_files_fetch))
        .route("/tbox/api/files/favorites", get(files_extra_handlers::get_file_favorites))
        .route("/api/files/favorites", get(files_extra_handlers::get_file_favorites))
        .route("/tbox/api/files/recent", get(files_extra_handlers::get_recent_files))
        .route("/api/files/recent", get(files_extra_handlers::get_recent_files))
        .route("/tbox/api/files/zip", post(files_extra_handlers::post_files_zip))
        .route("/api/files/zip", post(files_extra_handlers::post_files_zip))
        .route("/tbox/api/files/trash", get(files_handlers::get_trash))
        .route("/api/files/trash", get(files_handlers::get_trash))
        .route("/tbox/api/access/people", get(access_handlers::get_access_people))
        .route("/api/access/people", get(access_handlers::get_access_people))
        .route("/tbox/api/grants/mine", get(access_handlers::get_grants_mine))
        .route("/api/grants/mine", get(access_handlers::get_grants_mine))
        .route("/tbox/api/access-requests", get(access_handlers::get_access_requests).post(access_handlers::post_access_request))
        .route("/api/access-requests", get(access_handlers::get_access_requests).post(access_handlers::post_access_request))
        .route("/tbox/api/access-requests/{id}", post(access_handlers::post_decide_access_request).delete(access_handlers::delete_cancel_access_request))
        .route("/api/access-requests/{id}", post(access_handlers::post_decide_access_request).delete(access_handlers::delete_cancel_access_request))
        .route("/tbox/api/files/{id}/favorite", put(files_extra_handlers::put_file_favorite).delete(files_extra_handlers::delete_file_favorite))
        .route("/api/files/{id}/favorite", put(files_extra_handlers::put_file_favorite).delete(files_extra_handlers::delete_file_favorite))
        .route("/tbox/api/files/{id}/exec-download", post(files_extra_handlers::post_file_exec_download))
        .route("/api/files/{id}/exec-download", post(files_extra_handlers::post_file_exec_download))
        .route("/tbox/api/files/{id}/grants", get(access_handlers::get_file_grants).post(access_handlers::post_file_grant))
        .route("/api/files/{id}/grants", get(access_handlers::get_file_grants).post(access_handlers::post_file_grant))
        .route("/tbox/api/files/{id}/grants/{uid}", delete(access_handlers::delete_file_grant))
        .route("/api/files/{id}/grants/{uid}", delete(access_handlers::delete_file_grant))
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
        // P3: Product Spaces & Dashboards
        .route("/tbox/spaces", get(product_spaces_handlers::spaces_page))
        .route("/spaces", get(product_spaces_handlers::spaces_page))
        .route("/tbox/api/me/home-dashboard", get(product_spaces_handlers::get_home_dashboard).patch(product_spaces_handlers::patch_home_dashboard))
        .route("/api/me/home-dashboard", get(product_spaces_handlers::get_home_dashboard).patch(product_spaces_handlers::patch_home_dashboard))
        .route("/tbox/api/me/product-home", get(product_spaces_handlers::get_product_home))
        .route("/api/me/product-home", get(product_spaces_handlers::get_product_home))
        .route("/tbox/api/product-spaces", get(product_spaces_handlers::get_product_spaces).post(product_spaces_handlers::post_product_space))
        .route("/api/product-spaces", get(product_spaces_handlers::get_product_spaces).post(product_spaces_handlers::post_product_space))
        .route("/tbox/api/product-spaces/join", post(product_spaces_handlers::post_product_space_join))
        .route("/api/product-spaces/join", post(product_spaces_handlers::post_product_space_join))
        .route("/tbox/api/product-spaces/{id}", get(product_spaces_handlers::get_product_space).patch(product_spaces_handlers::patch_product_space))
        .route("/api/product-spaces/{id}", get(product_spaces_handlers::get_product_space).patch(product_spaces_handlers::patch_product_space))
        .route("/tbox/api/product-spaces/{id}/home", get(product_spaces_handlers::get_product_space_home))
        .route("/api/product-spaces/{id}/home", get(product_spaces_handlers::get_product_space_home))
        .route("/tbox/api/product-spaces/{id}/dashboard", get(product_spaces_handlers::get_product_space_dashboard).patch(product_spaces_handlers::patch_product_space_dashboard))
        .route("/api/product-spaces/{id}/dashboard", get(product_spaces_handlers::get_product_space_dashboard).patch(product_spaces_handlers::patch_product_space_dashboard))
        .route("/tbox/api/product-spaces/{id}/members", get(product_spaces_handlers::get_product_space_members))
        .route("/api/product-spaces/{id}/members", get(product_spaces_handlers::get_product_space_members))
        .route("/tbox/api/product-spaces/{id}/members/{uid}", patch(product_spaces_handlers::patch_product_space_member).delete(product_spaces_handlers::delete_product_space_member))
        .route("/api/product-spaces/{id}/members/{uid}", patch(product_spaces_handlers::patch_product_space_member).delete(product_spaces_handlers::delete_product_space_member))
        .route("/tbox/api/product-spaces/{id}/invites", get(product_spaces_handlers::get_product_space_invites).post(product_spaces_handlers::post_product_space_invite))
        .route("/api/product-spaces/{id}/invites", get(product_spaces_handlers::get_product_space_invites).post(product_spaces_handlers::post_product_space_invite))
        .route("/tbox/api/product-spaces/{id}/invites/{iid}", delete(product_spaces_handlers::delete_product_space_invite))
        .route("/api/product-spaces/{id}/invites/{iid}", delete(product_spaces_handlers::delete_product_space_invite))
        .route("/tbox/api/product-spaces/{id}/transfer", post(product_spaces_handlers::post_product_space_transfer))
        .route("/api/product-spaces/{id}/transfer", post(product_spaces_handlers::post_product_space_transfer))
        .route("/tbox/api/product-spaces/{id}/items", get(product_spaces_handlers::get_product_space_items).post(product_spaces_handlers::post_product_space_item))
        .route("/api/product-spaces/{id}/items", get(product_spaces_handlers::get_product_space_items).post(product_spaces_handlers::post_product_space_item))
        .route("/tbox/api/product-spaces/{id}/items/{iid}", get(product_spaces_handlers::get_product_space_item).patch(product_spaces_handlers::patch_product_space_item).delete(product_spaces_handlers::delete_product_space_item))
        .route("/api/product-spaces/{id}/items/{iid}", get(product_spaces_handlers::get_product_space_item).patch(product_spaces_handlers::patch_product_space_item).delete(product_spaces_handlers::delete_product_space_item))
        .route("/tbox/api/product-spaces/{id}/items/{iid}/download", get(product_spaces_handlers::get_product_space_item_download))
        .route("/api/product-spaces/{id}/items/{iid}/download", get(product_spaces_handlers::get_product_space_item_download))
        // P3: Member Onboarding, Invites, Invite Requests, Welcome
        .route("/tbox/join", get(member_handlers::join_page))
        .route("/join", get(member_handlers::join_page))
        .route("/tbox/api/register", post(member_handlers::post_register))
        .route("/api/register", post(member_handlers::post_register))
        .route("/tbox/welcome", get(member_handlers::welcome_page))
        .route("/welcome", get(member_handlers::welcome_page))
        .route("/tbox/request-invite", get(member_handlers::request_invite_page))
        .route("/request-invite", get(member_handlers::request_invite_page))
        .route("/tbox/request-invite/status", get(member_handlers::request_invite_status_page))
        .route("/request-invite/status", get(member_handlers::request_invite_status_page))
        .route("/tbox/api/invite-requests", get(member_handlers::get_invite_requests).post(member_handlers::post_invite_requests))
        .route("/api/invite-requests", get(member_handlers::get_invite_requests).post(member_handlers::post_invite_requests))
        .route("/tbox/api/invite-requests/status", post(member_handlers::post_invite_requests_status))
        .route("/api/invite-requests/status", post(member_handlers::post_invite_requests_status))
        .route("/tbox/api/invite-requests/{id}/decide", post(member_handlers::post_invite_request_decide))
        .route("/api/invite-requests/{id}/decide", post(member_handlers::post_invite_request_decide))
        .route("/tbox/api/invites", get(member_handlers::get_invites).post(member_handlers::post_invites))
        .route("/api/invites", get(member_handlers::get_invites).post(member_handlers::post_invites))
        .route("/tbox/api/invites/{id}", delete(member_handlers::delete_invite))
        .route("/api/invites/{id}", delete(member_handlers::delete_invite))
        .route("/tbox/api/member-installer", post(programs_handlers::post_member_installer))
        .route("/api/member-installer", post(programs_handlers::post_member_installer))
        // P6-C: Assistant, Client Release/Diagnostics & Programs
        .route("/tbox/api/assistant/chat", get(assistant_handlers::get_assistant_chat).post(assistant_handlers::post_assistant_chat))
        .route("/api/assistant/chat", get(assistant_handlers::get_assistant_chat).post(assistant_handlers::post_assistant_chat))
        .route("/tbox/api/assistant/runs", get(assistant_handlers::get_assistant_runs).post(assistant_handlers::post_assistant_runs))
        .route("/api/assistant/runs", get(assistant_handlers::get_assistant_runs).post(assistant_handlers::post_assistant_runs))
        .route("/tbox/api/assistant/runs/{id}", get(assistant_handlers::get_assistant_run))
        .route("/api/assistant/runs/{id}", get(assistant_handlers::get_assistant_run))
        .route("/tbox/api/assistant/runs/{id}/events", get(assistant_handlers::get_assistant_run_events))
        .route("/api/assistant/runs/{id}/events", get(assistant_handlers::get_assistant_run_events))
        .route("/tbox/api/assistant/runs/{id}/cancel", post(assistant_handlers::post_assistant_run_cancel))
        .route("/api/assistant/runs/{id}/cancel", post(assistant_handlers::post_assistant_run_cancel))
        .route("/tbox/api/assistant/runs/{id}/confirm", post(assistant_handlers::post_assistant_run_confirm))
        .route("/api/assistant/runs/{id}/confirm", post(assistant_handlers::post_assistant_run_confirm))
        .route("/tbox/api/client/release", get(client_handlers::get_client_release))
        .route("/api/client/release", get(client_handlers::get_client_release))
        .route("/tbox/api/client/diagnostics", get(client_handlers::get_client_diagnostics).post(client_handlers::post_client_diagnostics).delete(client_handlers::delete_client_diagnostics))
        .route("/api/client/diagnostics", get(client_handlers::get_client_diagnostics).post(client_handlers::post_client_diagnostics).delete(client_handlers::delete_client_diagnostics))
        .route("/tbox/admin/client-diagnostics", get(client_handlers::admin_client_diagnostics_page))
        .route("/admin/client-diagnostics", get(client_handlers::admin_client_diagnostics_page))
        .route("/tbox/api/admin/client-diagnostics", get(client_handlers::get_admin_client_diagnostics).post(client_handlers::post_admin_client_diagnostics))
        .route("/api/admin/client-diagnostics", get(client_handlers::get_admin_client_diagnostics).post(client_handlers::post_admin_client_diagnostics))
        .route("/tbox/programs", get(programs_handlers::programs_page))
        .route("/programs", get(programs_handlers::programs_page))
        .route("/tbox/api/programs", get(programs_handlers::get_programs).post(programs_handlers::post_programs))
        .route("/api/programs", get(programs_handlers::get_programs).post(programs_handlers::post_programs))
        .route("/tbox/api/programs/{id}/download", post(programs_handlers::post_program_download))
        .route("/api/programs/{id}/download", post(programs_handlers::post_program_download))
        .route("/tbox/api/programs/{id}/restore", post(programs_handlers::post_program_restore))
        .route("/api/programs/{id}/restore", post(programs_handlers::post_program_restore))
        .route("/tbox/api/programs/{id}/withdraw", post(programs_handlers::post_program_withdraw))
        .route("/api/programs/{id}/withdraw", post(programs_handlers::post_program_withdraw))
        // P3: Messenger, AI, Assist, Member AI Settings
        .route("/tbox/messages", get(messenger_handlers::messages_page))
        .route("/messages", get(messenger_handlers::messages_page))
        .route("/tbox/api/messages/ai", get(messenger_handlers::get_messages_ai).post(messenger_handlers::post_messages_ai))
        .route("/api/messages/ai", get(messenger_handlers::get_messages_ai).post(messenger_handlers::post_messages_ai))
        .route("/tbox/api/messages/assist", get(messenger_handlers::get_messages_assist).post(messenger_handlers::post_messages_assist))
        .route("/api/messages/assist", get(messenger_handlers::get_messages_assist).post(messenger_handlers::post_messages_assist))
        .route("/tbox/api/messages/attachments/{id}", get(messenger_handlers::get_messages_attachment))
        .route("/api/messages/attachments/{id}", get(messenger_handlers::get_messages_attachment))
        .route("/tbox/api/member-ai-settings", get(messenger_handlers::get_member_ai_settings).post(messenger_handlers::post_member_ai_settings))
        .route("/api/member-ai-settings", get(messenger_handlers::get_member_ai_settings).post(messenger_handlers::post_member_ai_settings))
        .route("/tbox/api/messages", get(messenger_handlers::get_messages_people))
        .route("/api/messages", get(messenger_handlers::get_messages_people))
        .route("/tbox/api/messages/{id}", get(messenger_handlers::get_peer_messages).post(messenger_handlers::post_peer_message).patch(messenger_handlers::patch_peer_messages_read))
        .route("/api/messages/{id}", get(messenger_handlers::get_peer_messages).post(messenger_handlers::post_peer_message).patch(messenger_handlers::patch_peer_messages_read))
        .route("/community/whiteboard-relay", get(whiteboard_relay::whiteboard_relay_ws))
        .route("/erp", get(erp_proxy::erp_root_redirect))
        .route("/erp/", any(erp_proxy::proxy_erp))
        .route("/erp/{*rest}", any(erp_proxy::proxy_erp))
        .route("/fpa", get(fpa_handlers::fpa_root_redirect))
        .route("/fpa/", get(fpa_handlers::fpa_page))
        .route("/fpa/api/summary", get(fpa_handlers::get_fpa_summary))
        .route("/fpa/api/refresh", post(fpa_handlers::post_fpa_refresh))
        .route("/fpa/api/bundle/{site}", get(fpa_handlers::get_fpa_bundle))
        // P4: Document Review & Annotation
        .route("/review", get(review_handlers::review_root_redirect))
        .route("/review/", get(review_handlers::review_index_page))
        .route("/review/{id}", get(review_handlers::review_board_page))
        .route(
            "/review/api/docs",
            get(review_handlers::get_review_docs).post(review_handlers::post_review_doc_upload),
        )
        .route(
            "/review/api/docs/import",
            post(review_handlers::post_review_doc_import),
        )
        .route(
            "/review/api/docs/{id}",
            get(review_handlers::get_review_doc_detail)
                .patch(review_handlers::patch_review_doc)
                .delete(review_handlers::delete_review_doc),
        )
        .route(
            "/review/api/docs/{id}/versions",
            post(review_handlers::post_review_version),
        )
        .route(
            "/review/api/docs/{id}/versions/{ver}/raw-html",
            get(review_handlers::get_review_raw_html),
        )
        .route(
            "/review/api/docs/{id}/versions/{ver}/source",
            get(review_handlers::get_review_version_source),
        )
        .route(
            "/review/api/docs/{id}/versions/{ver}/download",
            get(review_handlers::get_review_version_download),
        )
        .route(
            "/review/api/docs/{id}/versions/{ver}/report",
            get(review_handlers::get_review_version_report),
        )
        .route(
            "/review/api/docs/{id}/versions/{ver}/pages/{num}/image",
            get(review_handlers::get_review_page_image),
        )
        .route(
            "/review/api/docs/{id}/versions/{ver}/pages/{num}/blocks",
            get(review_handlers::get_review_page_blocks)
                .patch(review_handlers::patch_review_page_blocks),
        )
        .route(
            "/review/api/docs/{id}/versions/{ver}/pages/{num}/elements",
            get(review_handlers::get_review_page_elements)
                .post(review_handlers::post_review_page_elements),
        )
        .route(
            "/review/api/docs/{id}/versions/{ver}/pages/{num}/relay-ticket",
            post(review_handlers::post_review_relay_ticket),
        )
        .route(
            "/review/api/docs/{id}/versions/{ver}/pages/{num}/meta",
            patch(review_handlers::patch_review_page_meta),
        )
        // P4.5: SQL Workbench HTML shell
        .route("/sql", get(sql_handlers::sql_root_redirect))
        .route("/sql/", get(sql_handlers::sql_index_page))
        .route(
            "/sql/gcp-callback",
            get(sql_handlers::sql_gcp_oauth_callback_page),
        )
        // P5: Data Atlas HTML shell & OAuth callback
        .route("/atlas", get(atlas_handlers::atlas_root_redirect))
        .route("/atlas/", get(atlas_handlers::atlas_index_page))
        .route(
            "/atlas/oauth/google/callback",
            get(atlas_handlers::get_atlas_oauth_google_callback),
        )
        .route(
            "/atlas/oauth/notion/callback",
            get(atlas_handlers::get_atlas_oauth_notion_callback),
        )
        // P5.5: Unified Messenger Hub HTML shell & local-only Iris webhooks
        .route("/hub", get(mhub_handlers::hub_root_redirect))
        .route("/hub/", get(mhub_handlers::hub_index_page))
        .route("/api/webhooks/iris", post(mhub_handlers::post_iris_webhook))
        .route("/api/iris/webhook", post(mhub_handlers::post_iris_webhook))
        .route("/assets", any(legacy_assets_redirect))
        .route("/assets/", any(legacy_assets_redirect))
        .route("/assets/{*path}", any(legacy_assets_redirect))
        .nest_service("/tbox/assets/rust", rust_assets_service)
        .nest_service("/tbox/assets", public_assets_service)
        .fallback(not_found_fallback)
        .with_state(state.clone())
        .merge(
            Router::new()
                .route(
                    "/review/api/docs/{id}/versions/{ver}/pages/{num}/comments",
                    get(review_handlers::get_review_page_comments)
                        .post(review_handlers::post_review_page_comment),
                )
                .route(
                    "/review/api/comments/{cid}",
                    patch(review_handlers::patch_review_comment)
                        .delete(review_handlers::delete_review_comment),
                )
                .route("/sql/api/bootstrap", get(sql_handlers::get_sql_bootstrap))
                .route(
                    "/sql/api/assets",
                    get(sql_handlers::get_sql_assets).post(sql_handlers::post_sql_asset),
                )
                .route(
                    "/sql/api/assets/{id}",
                    get(sql_handlers::get_sql_asset_detail)
                        .patch(sql_handlers::patch_sql_asset)
                        .delete(sql_handlers::delete_sql_asset),
                )
                .route(
                    "/sql/api/assets/{id}/versions",
                    get(sql_handlers::get_sql_asset_versions),
                )
                .route(
                    "/sql/api/assets/{id}/restore/{ver}",
                    post(sql_handlers::post_sql_asset_restore),
                )
                .route(
                    "/sql/api/glossaries",
                    get(sql_handlers::get_sql_glossaries).post(sql_handlers::post_sql_glossary),
                )
                .route(
                    "/sql/api/glossaries/{id}",
                    patch(sql_handlers::patch_sql_glossary)
                        .delete(sql_handlers::delete_sql_glossary),
                )
                .route(
                    "/sql/api/pipelines",
                    get(sql_handlers::get_sql_pipelines).post(sql_handlers::post_sql_pipeline),
                )
                .route(
                    "/sql/api/pipelines/{id}",
                    patch(sql_handlers::patch_sql_pipeline)
                        .delete(sql_handlers::delete_sql_pipeline),
                )
                .route(
                    "/sql/api/pipeline-runs",
                    get(sql_handlers::get_sql_pipeline_runs)
                        .post(sql_handlers::post_sql_pipeline_run),
                )
                .route(
                    "/sql/api/tbox-files",
                    get(sql_handlers::list_tbox_files_for_sql),
                )
                .route(
                    "/sql/api/tbox-files/{id}/raw",
                    get(sql_handlers::get_tbox_file_for_sql),
                )
                .route("/atlas/api/bootstrap", get(atlas_handlers::get_atlas_bootstrap))
                .route("/atlas/api/workboard", get(atlas_handlers::get_atlas_workboard))
                .route(
                    "/atlas/api/workboard/refresh",
                    post(atlas_handlers::post_atlas_workboard_refresh),
                )
                .route(
                    "/atlas/api/workboard/checks",
                    post(atlas_handlers::post_atlas_workboard_check),
                )
                .route("/atlas/api/departments", get(atlas_handlers::get_atlas_departments))
                .route("/atlas/api/departments/{code}", patch(atlas_handlers::patch_atlas_department))
                .route("/atlas/api/coverage", get(atlas_handlers::get_atlas_coverage))
                .route("/atlas/api/assets", get(atlas_handlers::get_atlas_assets))
                .route(
                    "/atlas/api/assets/new-workbook",
                    post(atlas_handlers::post_atlas_new_workbook),
                )
                .route(
                    "/atlas/api/assets/new-document",
                    post(atlas_handlers::post_atlas_new_document),
                )
                .route("/atlas/api/assets/{id}", get(atlas_handlers::get_atlas_asset_detail))
                .route(
                    "/atlas/api/assets/{id}/editor",
                    get(atlas_handlers::get_atlas_asset_editor),
                )
                .route(
                    "/atlas/api/assets/{id}/workbook",
                    axum::routing::put(atlas_handlers::put_atlas_asset_workbook),
                )
                .route(
                    "/atlas/api/assets/{id}/document",
                    axum::routing::put(atlas_handlers::put_atlas_asset_document),
                )
                .route(
                    "/atlas/api/assets/{id}/export-csv",
                    get(atlas_handlers::get_atlas_asset_export_csv),
                )
                .route(
                    "/atlas/api/assets/{id}/export-xlsx",
                    get(atlas_handlers::get_atlas_asset_export_xlsx),
                )
                .route(
                    "/atlas/api/lineage",
                    get(atlas_handlers::get_atlas_lineage).post(atlas_handlers::post_atlas_lineage),
                )
                .route(
                    "/atlas/api/connections",
                    get(atlas_handlers::get_atlas_connections)
                        .post(atlas_handlers::post_atlas_connection),
                )
                .route(
                    "/atlas/api/connections/{id}",
                    patch(atlas_handlers::patch_atlas_connection)
                        .delete(atlas_handlers::delete_atlas_connection),
                )
                .route(
                    "/atlas/api/connections/{id}/test",
                    post(atlas_handlers::post_atlas_connection_test),
                )
                .route(
                    "/atlas/api/connections/{id}/sync",
                    post(atlas_handlers::post_atlas_connection_sync),
                )
                .route(
                    "/atlas/api/oauth/google/start",
                    post(atlas_handlers::post_atlas_oauth_google_start),
                )
                .route(
                    "/atlas/api/oauth/notion/app",
                    get(atlas_handlers::get_atlas_oauth_notion_app)
                        .post(atlas_handlers::post_atlas_oauth_notion_app),
                )
                .route(
                    "/atlas/api/oauth/notion/start",
                    post(atlas_handlers::post_atlas_oauth_notion_start),
                )
                .route("/atlas/api/rag/status", get(atlas_handlers::get_atlas_rag_status))
                .route(
                    "/atlas/api/rag/embed-sync",
                    post(atlas_handlers::post_atlas_rag_embed_sync),
                )
                .route("/atlas/api/rag/query", post(atlas_handlers::post_atlas_rag_query))
                .route(
                    "/atlas/api/rag/dept-briefing",
                    post(atlas_handlers::post_atlas_rag_dept_briefing),
                )
                .route(
                    "/atlas/api/rag/runs/{id}",
                    get(atlas_handlers::get_atlas_rag_run_detail),
                )
                .route(
                    "/atlas/api/rag/runs/{id}/export.xlsx",
                    get(atlas_handlers::get_atlas_rag_run_xlsx),
                )
                .route(
                    "/atlas/api/rag/runs/{id}/report.html",
                    get(atlas_handlers::get_atlas_rag_run_html),
                )
                .route(
                    "/atlas/api/rag/runs/{id}/review-link",
                    patch(atlas_handlers::patch_atlas_rag_run_review_link),
                )
                .route(
                    "/atlas/api/rag/runs/{id}/followup",
                    post(atlas_handlers::post_atlas_rag_run_followup),
                )
                .route(
                    "/atlas/api/collector/status",
                    get(collector_handlers::get_collector_status),
                )
                .route(
                    "/atlas/api/collector/departments",
                    post(collector_handlers::post_collector_department),
                )
                .route(
                    "/atlas/api/collector/manual",
                    post(collector_handlers::post_collector_manual),
                )
                .route(
                    "/atlas/api/collector/notion-discover",
                    get(collector_handlers::get_collector_notion_discover),
                )
                .route(
                    "/atlas/api/collector/notion-sync",
                    post(collector_handlers::post_collector_notion_sync),
                )
                .route(
                    "/atlas/api/collector/notion-sync-all",
                    post(collector_handlers::post_collector_notion_sync_all),
                )
                .route(
                    "/atlas/api/collector/telegram-sync",
                    post(collector_handlers::post_collector_telegram_sync),
                )
                .route("/hub/api/bootstrap", get(mhub_handlers::get_hub_bootstrap))
                .route("/hub/api/poll", get(mhub_handlers::get_hub_poll))
                .route("/hub/api/messages", get(mhub_handlers::get_hub_messages))
                .route("/hub/api/media", get(mhub_handlers::get_hub_media))
                .route("/hub/api/rooms/sync", post(mhub_handlers::post_hub_rooms_sync))
                .route(
                    "/hub/api/rooms/favorite",
                    post(mhub_handlers::post_hub_room_favorite),
                )
                .route("/hub/api/rooms/note", post(mhub_handlers::post_hub_room_note))
                .route(
                    "/hub/api/messages/pin",
                    post(mhub_handlers::post_hub_message_pin),
                )
                .route(
                    "/hub/api/mock/incoming",
                    post(mhub_handlers::post_hub_mock_incoming),
                )
                .route("/hub/api/config", post(mhub_handlers::post_hub_iris_config))
                .route(
                    "/hub/api/platforms/config",
                    post(mhub_handlers::post_hub_platform_config),
                )
                .route(
                    "/hub/api/atlas-search",
                    get(mhub_handlers::get_hub_atlas_search),
                )
                .route(
                    "/hub/api/save-to-atlas",
                    post(mhub_handlers::post_hub_save_to_atlas),
                )
                .route(
                    "/hub/api/briefing",
                    get(mhub_handlers::get_hub_briefing),
                )
                .route(
                    "/hub/api/briefing/refresh",
                    post(mhub_handlers::post_hub_briefing_refresh),
                )
                .route(
                    "/hub/api/briefing/message-copilot",
                    post(mhub_handlers::post_hub_message_copilot),
                )
                .route(
                    "/hub/api/briefing/send-self",
                    post(mhub_handlers::post_hub_briefing_send_self),
                )
                .route(
                    "/hub/api/drafts",
                    get(mhub_handlers::get_hub_drafts).post(mhub_handlers::post_hub_draft_create),
                )
                .route(
                    "/hub/api/drafts/{id}",
                    patch(mhub_handlers::patch_hub_draft).delete(mhub_handlers::delete_hub_draft),
                )
                .route(
                    "/hub/api/drafts/{id}/send-self",
                    post(mhub_handlers::post_hub_draft_send_self),
                )
                .route(
                    "/hub/api/drafts/{id}/approve-send",
                    post(mhub_handlers::post_hub_draft_approve_send),
                )
                .with_state(state.clone())
                .layer(DefaultBodyLimit::max(2 * 1024 * 1024))
                .layer(RequestBodyLimitLayer::new(2 * 1024 * 1024)),
        )
        .merge(
            Router::new()
                .route(
                    "/atlas/api/looker-studio/{id}/snapshot",
                    post(atlas_handlers::post_atlas_looker_snapshot),
                )
                .route(
                    "/atlas/api/collector/upload",
                    post(collector_handlers::post_collector_upload),
                )
                .route("/hub/api/send", post(mhub_handlers::post_hub_send))
                .with_state(state.clone())
                .layer(DefaultBodyLimit::max(55 * 1024 * 1024))
                .layer(RequestBodyLimitLayer::new(55 * 1024 * 1024)),
        )
        .merge(moa_community::p4_router(
            state.db.clone(),
            Arc::new(state.config.clone()),
        ))
        .merge(moa_mcp::mcp_router(
            state.db.clone(),
            Arc::new(state.config.clone()),
        ))
        .layer(middleware::from_fn_with_state(state, security_headers))
        .layer(CompressionLayer::new())
        .layer(DefaultBodyLimit::max(101 * 1024 * 1024))
        .layer(RequestBodyLimitLayer::new(101 * 1024 * 1024))
}

pub fn to_page_user(u: &moa_db::models::UserRow) -> PageUser {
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

async fn login_page(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    if resolve_session(&state, &headers).await.is_some() {
        return redirect_found("/");
    }
    let data_to = match q.get("to").map(String::as_str) {
        Some("tbox") => "tbox",
        Some("community") => "community",
        Some("erp") => "erp",
        Some("fpa") => "fpa",
        _ => "home",
    };
    let prefs = parse_design_prefs(&headers, false);
    no_store_html(
        StatusCode::OK,
        canon_pages::render_login_page(&state.config.public_assets_dir, &prefs, data_to),
    )
}

async fn files_page(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let Some(sess) = resolve_session_with_ip(&state, &headers, ctx.client_ip.as_deref()).await else {
        return redirect_found("/tbox/login?to=tbox");
    };
    let forced_step = next_forced_step(
        &sess.real_role,
        sess.user.must_change_password,
        sess.user.mfa_enabled,
        sess.user.mfa_recovery_required,
    );
    if forced_step.is_none() {
        if let Some(blocked) =
            check_consent_gate(&state, &ctx, &sess, "GET /tbox/", true, Some("/tbox/")).await
        {
            return blocked;
        }
    }
    let prefs = parse_design_prefs(&headers, sess.user.high_contrast);
    let can_upload = state
        .db
        .list_permissions(&sess.user.role)
        .await
        .map(|rows| rows.into_iter().any(|p| p.can_upload))
        .unwrap_or(false);
    let team_name = match sess.user.team_id {
        Some(tid) if sess.acting => state.db.get_team_name(tid).await.ok().flatten(),
        _ => None,
    };
    let opts = ShellOptions {
        title: "자료실",
        active_nav: "files",
        page_key: "files",
        msg_top: false,
        help_key: Some("files"),
        alerts_pwa: false,
        acting: sess.acting,
        real_role: &sess.real_role,
        acting_team_name: team_name.as_deref(),
        sidebar_collapsed: sidebar_collapsed_from_headers(&headers),
    };
    no_store_html(
        StatusCode::OK,
        canon_pages::render_files_page(
            &state.config.public_assets_dir,
            &state.config.repo_root,
            &prefs,
            &to_page_user(&sess.user),
            &opts,
            can_upload,
            forced_step,
        ),
    )
}

async fn settings_page(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let Some(sess) = resolve_session_with_ip(&state, &headers, ctx.client_ip.as_deref()).await else {
        return redirect_found("/tbox/login?to=/tbox/settings");
    };
    if let Some(blocked) =
        check_forced_gate(&state, &ctx, &sess, "GET /tbox/settings", true, false).await
    {
        return blocked;
    }
    if let Some(blocked) = check_consent_gate(
        &state,
        &ctx,
        &sess,
        "GET /tbox/settings",
        true,
        Some("/tbox/settings"),
    )
    .await
    {
        return blocked;
    }
    let prefs = parse_design_prefs(&headers, sess.user.high_contrast);
    let team_name = match sess.user.team_id {
        Some(tid) if sess.acting => state.db.get_team_name(tid).await.ok().flatten(),
        _ => None,
    };
    let opts = ShellOptions {
        title: "내 계정",
        active_nav: "settings",
        page_key: "settings",
        msg_top: false,
        help_key: Some("settings"),
        alerts_pwa: false,
        acting: sess.acting,
        real_role: &sess.real_role,
        acting_team_name: team_name.as_deref(),
        sidebar_collapsed: sidebar_collapsed_from_headers(&headers),
    };
    no_store_html(
        StatusCode::OK,
        canon_pages::render_settings_page(
            &state.config.public_assets_dir,
            &state.config.repo_root,
            &prefs,
            &to_page_user(&sess.user),
            &opts,
        ),
    )
}

async fn activity_page(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let Some(sess) = resolve_session_with_ip(&state, &headers, ctx.client_ip.as_deref()).await else {
        return redirect_found("/tbox/login?to=/tbox/activity");
    };
    if let Some(blocked) =
        check_forced_gate(&state, &ctx, &sess, "GET /tbox/activity", true, false).await
    {
        return blocked;
    }
    if let Some(blocked) = check_consent_gate(
        &state,
        &ctx,
        &sess,
        "GET /tbox/activity",
        true,
        Some("/tbox/activity"),
    )
    .await
    {
        return blocked;
    }
    let prefs = parse_design_prefs(&headers, sess.user.high_contrast);
    let team_name = match sess.user.team_id {
        Some(tid) if sess.acting => state.db.get_team_name(tid).await.ok().flatten(),
        _ => None,
    };
    let opts = ShellOptions {
        title: "내 활동",
        active_nav: "activity",
        page_key: "activity",
        msg_top: false,
        help_key: Some("activity"),
        alerts_pwa: false,
        acting: sess.acting,
        real_role: &sess.real_role,
        acting_team_name: team_name.as_deref(),
        sidebar_collapsed: sidebar_collapsed_from_headers(&headers),
    };
    no_store_html(
        StatusCode::OK,
        canon_pages::render_activity_page(
            &state.config.public_assets_dir,
            &state.config.repo_root,
            &prefs,
            &to_page_user(&sess.user),
            &opts,
        ),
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

async fn legacy_assets_redirect(uri: Uri) -> Response {
    let raw_pq = uri.path_and_query().map(|pq| pq.as_str()).unwrap_or("/assets/");
    let suffix = raw_pq.strip_prefix("/assets").unwrap_or("/");
    let dest = if suffix.is_empty() || suffix.starts_with('?') {
        format!("/tbox/assets/{suffix}")
    } else {
        format!("/tbox/assets{suffix}")
    };
    Redirect::permanent(&dest).into_response()
}

async fn not_found_fallback(headers: HeaderMap, uri: Uri) -> Response {
    let p = uri.path();
    if p.starts_with("/api/")
        || p.starts_with("/tbox/api/")
        || p.starts_with("/community/api/")
        || p.starts_with("/fpa/api/")
        || p.starts_with("/review/api/")
        || p.starts_with("/atlas/api/")
        || p.starts_with("/hub/api/")
        || p.starts_with("/tbox/api/ops/")
        || p.starts_with("/api/ops/")
    {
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

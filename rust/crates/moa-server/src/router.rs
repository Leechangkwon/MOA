use std::collections::HashMap;

use axum::extract::{Query, State};
use axum::http::{header::CACHE_CONTROL, HeaderValue, StatusCode, Uri};
use axum::middleware;
use axum::response::{Html, IntoResponse, Json, Response};
use axum::routing::get;
use axum::Router;
use chrono::Utc;
use moa_core::AppConfig;
use moa_db::{Database, HealthState};
use moa_web::pages;
use serde::Serialize;
use tower_http::compression::CompressionLayer;
use tower_http::limit::RequestBodyLimitLayer;
use tower_http::services::ServeDir;

use crate::middleware::security_headers;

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
    let assets_service = ServeDir::new(&state.config.assets_dir);

    Router::new()
        .route("/", get(launcher_page))
        .route("/tbox/login", get(login_page))
        .route("/tbox/api/health", get(health_check))
        .route("/api/health", get(health_check))
        .route("/tbox/api/time", get(time_check))
        .route("/api/time", get(time_check))
        .route("/community/whiteboard-relay", get(whiteboard_reserved))
        .nest_service("/tbox/assets", assets_service)
        .fallback(not_found_fallback)
        .layer(middleware::from_fn(security_headers))
        .layer(CompressionLayer::new())
        .layer(RequestBodyLimitLayer::new(101 * 1024 * 1024))
        .with_state(state)
}

async fn launcher_page(State(state): State<AppState>) -> impl IntoResponse {
    let html = pages::render_launcher_page(&state.config.app_url, env!("CARGO_PKG_VERSION"));
    no_store_html(StatusCode::OK, html)
}

async fn login_page(Query(q): Query<HashMap<String, String>>) -> impl IntoResponse {
    let next_path = q
        .get("next")
        .map(String::as_str)
        .filter(|s| s.starts_with('/') && !s.starts_with("//"));
    let html = pages::render_login_page(next_path);
    no_store_html(StatusCode::OK, html)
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

async fn not_found_fallback(uri: Uri) -> Response {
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
    no_store_html(StatusCode::NOT_FOUND, pages::render_not_found_page())
}

fn no_store_html(status: StatusCode, body: String) -> Response {
    let mut res = (status, Html(body)).into_response();
    res.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    res
}

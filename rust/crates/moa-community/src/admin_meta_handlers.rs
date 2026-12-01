use std::collections::{HashMap, HashSet};

use axum::extract::{Extension, Path as AxumPath, State};
use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE, ETAG, IF_NONE_MATCH};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use chrono::{DateTime, Utc};
use serde_json::{json, Value};
use sqlx::{FromRow, PgPool};
use uuid::Uuid;

use moa_core::authz::{can_community_write, ROLE_ADMIN, ROLE_EMPLOYEE, ROLE_GUEST, ROLE_MANAGER};
use moa_core::RequestContext;

use crate::boards_handlers::sql_error_code;
use crate::context::{audit_community, bad_req, json_err, parse_pos_num, require_community, CommunityState};
use crate::doc::is_embed_host;
use crate::palette::{self, PaletteRow};

/// Maximum live allowed external embed domains (`COMMUNITY_EMBED_MAX_DOMAINS`).
const EMBED_MAX_DOMAINS: i64 = 20;
/// Popular documents lookback window in days.
const POPULAR_DAYS: i32 = 30;
/// Popular documents result limit.
const POPULAR_LIMIT: i32 = 20;

#[derive(Debug, Clone, FromRow)]
pub struct DbPaletteRow {
    pub id: i64,
    pub name: String,
    pub light_hex: String,
    pub dark_hex: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: Option<DateTime<Utc>>,
}

/// Checks whether an `sqlx::Error` indicates missing/ungranted palette table (`42P01` or `42501`).
fn is_palette_unavailable(err: &sqlx::Error) -> bool {
    matches!(
        sql_error_code(err).as_deref(),
        Some("42P01") | Some("42501")
    )
}

/// Loads all live (`removed_at IS NULL`) valid palette rows from `community.palettes`, sorted via `palette::sorted`.
pub async fn live_palette_rows(pool: &PgPool) -> Result<(Vec<DbPaletteRow>, Vec<PaletteRow>), sqlx::Error> {
    let rows = sqlx::query_as::<_, DbPaletteRow>(
        "SELECT id, name, light_hex, dark_hex, created_at, updated_at \
           FROM community.palettes \
          WHERE removed_at IS NULL \
          ORDER BY name ASC",
    )
    .fetch_all(pool)
    .await?;

    let mut clean_db = Vec::new();
    let mut clean_pal = Vec::new();
    for r in rows {
        let pr = PaletteRow {
            name: r.name.clone(),
            light: r.light_hex.clone(),
            dark: r.dark_hex.clone(),
        };
        if palette::row_ok(&pr) {
            clean_db.push(r);
            clean_pal.push(pr);
        }
    }
    let sorted_pal = palette::sorted(&clean_pal);
    Ok((clean_db, sorted_pal))
}

/// Extracts hostname from an `app_url` (e.g. `https://moa.example.com:8443/tbox` -> `moa.example.com`).
fn parse_url_host(url: &str) -> Option<String> {
    let trimmed = url.trim();
    let after_scheme = if let Some(idx) = trimmed.find("://") {
        &trimmed[idx + 3..]
    } else {
        trimmed
    };
    let authority = after_scheme.split(['/', '?', '#']).next()?;
    let host_port = authority.rsplit('@').next()?;
    if host_port.starts_with('[') {
        return None;
    }
    let host = host_port.split(':').next()?.trim().to_ascii_lowercase();
    if host.is_empty() {
        None
    } else {
        Some(host)
    }
}

/// Returns true iff `host` is the app's own domain, a subdomain of it, or a parent domain of it.
pub fn is_self_embed_host(host: &str, app_url: &str, headers: &HeaderMap) -> bool {
    let target = host.trim().trim_end_matches('.').to_ascii_lowercase();
    if target.is_empty() {
        return true;
    }

    let mut self_hosts: Vec<String> = Vec::new();
    if let Some(h) = parse_url_host(app_url) {
        self_hosts.push(h);
    }
    if let Some(hdr) = headers.get("host").and_then(|v| v.to_str().ok()) {
        if let Some(h) = parse_url_host(hdr) {
            if !self_hosts.contains(&h) {
                self_hosts.push(h);
            }
        }
    }

    for sh in self_hosts {
        let s = sh.trim_end_matches('.');
        if s.is_empty() {
            continue;
        }
        if target == s
            || target.ends_with(&format!(".{s}"))
            || s.ends_with(&format!(".{target}"))
        {
            return true;
        }
    }
    false
}

/// `GET /community/palette.css` — Serves live admin-managed custom CSS color tokens on `:root`.
/// Uses `ETag` + `If-None-Match` -> 304 and `Cache-Control: private, max-age=604800`, degrading
/// gracefully on DB errors to an empty header-only stylesheet.
pub async fn palette_css(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let _session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.read",
        "GET /palette.css",
        false,
        false,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let pal_rows = match live_palette_rows(state.db.pool()).await {
        Ok((_, sorted)) => sorted,
        Err(_) => Vec::new(),
    };
    let ver = palette::version(&pal_rows);
    let etag = format!("\"{ver}\"");

    if let Some(inm) = headers.get(IF_NONE_MATCH).and_then(|v| v.to_str().ok()) {
        if inm.trim() == etag {
            let mut resp = (StatusCode::NOT_MODIFIED, "").into_response();
            let h = resp.headers_mut();
            h.insert(CONTENT_TYPE, HeaderValue::from_static("text/css; charset=utf-8"));
            h.insert(CACHE_CONTROL, HeaderValue::from_static("private, max-age=604800"));
            if let Ok(ev) = HeaderValue::from_str(&etag) {
                h.insert(ETAG, ev);
            }
            return resp;
        }
    }

    let css_body = palette::css(&pal_rows, &ver)
        .unwrap_or_else(|_| format!("/* qaredi palette v{ver} */\n"));

    let mut resp = (StatusCode::OK, css_body).into_response();
    let h = resp.headers_mut();
    h.insert(CONTENT_TYPE, HeaderValue::from_static("text/css; charset=utf-8"));
    h.insert(CACHE_CONTROL, HeaderValue::from_static("private, max-age=604800"));
    if let Ok(ev) = HeaderValue::from_str(&etag) {
        h.insert(ETAG, ev);
    }
    resp
}

/// `GET /community/api/palettes` — Admin list of live custom palette colors.
pub async fn palettes_list(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let _session = match require_community(
        &state,
        &ctx,
        &headers,
        "role:Admin",
        "GET /api/palettes",
        false,
        false,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let (db_rows, sorted_pal) = match live_palette_rows(state.db.pool()).await {
        Ok(pair) => pair,
        Err(err) => {
            if is_palette_unavailable(&err) {
                return (
                    StatusCode::SERVICE_UNAVAILABLE,
                    Json(json!({
                        "error": "팔레트 기능을 사용할 수 없습니다.",
                        "reason": "palette_unavailable",
                    })),
                )
                    .into_response();
            }
            return json_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "팔레트 목록을 불러오지 못했습니다.",
            );
        }
    };

    let ver = palette::version(&sorted_pal);
    let items: Vec<Value> = db_rows
        .into_iter()
        .map(|r| {
            json!({
                "id": r.id,
                "name": r.name,
                "light": r.light_hex,
                "dark": r.dark_hex,
                "created_at": r.created_at.to_rfc3339(),
                "updated_at": r.updated_at.map(|d| d.to_rfc3339()),
            })
        })
        .collect();

    (
        StatusCode::OK,
        Json(json!({
            "palettes": items,
            "version": ver,
            "max": palette::MAX_LIVE,
            "reserved": palette::reserved(),
        })),
    )
        .into_response()
}

/// `POST /community/api/palettes` — Admin adds a new custom palette color token.
pub async fn palettes_add(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    body: Result<Json<Value>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "role:Admin",
        "POST /api/palettes",
        false,
        true,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let Ok(Json(val)) = body else {
        return bad_req("JSON 요청 본문이 필요합니다.");
    };
    let Some(obj) = val.as_object() else {
        return bad_req("JSON 객체가 필요합니다.");
    };
    for k in obj.keys() {
        if !matches!(k.as_str(), "name" | "light" | "dark") {
            return bad_req("허용되지 않은 입력 키가 있습니다.");
        }
    }

    let name = obj
        .get("name")
        .and_then(Value::as_str)
        .map(|s| s.trim().to_ascii_lowercase())
        .unwrap_or_default();
    if let Some(reason) = palette::name_problem(&name) {
        let msg = if reason == "reserved" {
            "이미 기본 제공되는 색상 이름은 사용할 수 없습니다."
        } else {
            "색상 이름은 영문 소문자·숫자·하이픈만 쓸 수 있습니다 (1~30자)."
        };
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": msg, "reason": reason })),
        )
            .into_response();
    }

    let Some(light) = obj
        .get("light")
        .and_then(Value::as_str)
        .and_then(palette::norm_color)
    else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": "라이트 색상은 #RRGGBB 형태여야 합니다.",
                "reason": "bad_light",
            })),
        )
            .into_response();
    };
    let Some(dark) = obj
        .get("dark")
        .and_then(Value::as_str)
        .and_then(palette::norm_color)
    else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": "다크 색상은 #RRGGBB 형태여야 합니다.",
                "reason": "bad_dark",
            })),
        )
            .into_response();
    };

    let pool = state.db.pool();
    let mut tx = match pool.begin().await {
        Ok(t) => t,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "색상을 추가하지 못했습니다."),
    };

    if let Err(err) = sqlx::query("SELECT pg_advisory_xact_lock(hashtext('community.palettes'))")
        .execute(&mut *tx)
        .await
    {
        let _ = tx.rollback().await;
        if is_palette_unavailable(&err) {
            return (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({ "error": "팔레트 기능을 사용할 수 없습니다.", "reason": "palette_unavailable" })),
            )
                .into_response();
        }
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "색상을 추가하지 못했습니다.");
    }

    #[derive(FromRow)]
    struct CntRow {
        n: i64,
        same: i64,
    }
    let cnt = match sqlx::query_as::<_, CntRow>(
        "SELECT count(*)::bigint AS n, \
                count(*) FILTER (WHERE lower(name) = lower($1))::bigint AS same \
           FROM community.palettes WHERE removed_at IS NULL",
    )
    .bind(&name)
    .fetch_one(&mut *tx)
    .await
    {
        Ok(c) => c,
        Err(err) => {
            let _ = tx.rollback().await;
            if is_palette_unavailable(&err) {
                return (
                    StatusCode::SERVICE_UNAVAILABLE,
                    Json(json!({ "error": "팔레트 기능을 사용할 수 없습니다.", "reason": "palette_unavailable" })),
                )
                    .into_response();
            }
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "색상을 추가하지 못했습니다.");
        }
    };

    if cnt.same > 0 {
        let _ = tx.rollback().await;
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "이미 같은 이름의 색상이 있습니다.", "reason": "exists" })),
        )
            .into_response();
    }
    if cnt.n >= palette::MAX_LIVE as i64 {
        let _ = tx.rollback().await;
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": format!("사용자 정의 색상은 {}개까지 추가할 수 있습니다.", palette::MAX_LIVE),
                "reason": "too_many_palettes",
            })),
        )
            .into_response();
    }

    #[derive(FromRow)]
    struct NewPal {
        id: i64,
        created_at: DateTime<Utc>,
    }
    let inserted = match sqlx::query_as::<_, NewPal>(
        "INSERT INTO community.palettes (name, light_hex, dark_hex, created_by) \
         VALUES ($1, $2, $3, $4) \
         RETURNING id, created_at",
    )
    .bind(&name)
    .bind(&light)
    .bind(&dark)
    .bind(session.user.id)
    .fetch_one(&mut *tx)
    .await
    {
        Ok(r) => r,
        Err(err) => {
            let _ = tx.rollback().await;
            if sql_error_code(&err).as_deref() == Some("23505") {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(json!({ "error": "이미 같은 이름의 색상이 있습니다.", "reason": "exists" })),
                )
                    .into_response();
            }
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "색상을 추가하지 못했습니다.");
        }
    };

    if tx.commit().await.is_err() {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "색상을 추가하지 못했습니다.");
    }

    audit_community(
        &state,
        &ctx,
        Some(&session.user),
        "palette.add",
        Some("palette"),
        Some(inserted.id),
        Some(&name),
        "allow",
        None,
        Some(&json!({ "name": name, "light": light, "dark": dark })),
        "사용자 정의 팔레트 색상 추가",
    )
    .await;

    let ver = match live_palette_rows(pool).await {
        Ok((_, sorted)) => palette::version(&sorted),
        Err(_) => palette::version(&[]),
    };

    (
        StatusCode::CREATED,
        Json(json!({
            "palette": {
                "id": inserted.id,
                "name": name,
                "light": light,
                "dark": dark,
                "created_at": inserted.created_at.to_rfc3339(),
            },
            "version": ver,
        })),
    )
        .into_response()
}

/// `PATCH /community/api/palettes/{id}` — Admin updates `light`/`dark` hex values of a live color.
pub async fn palettes_update(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(id_str): AxumPath<String>,
    body: Result<Json<Value>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "role:Admin",
        "PATCH /api/palettes/{id}",
        false,
        true,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let Some(palette_id) = parse_pos_num(&id_str) else {
        return json_err(StatusCode::NOT_FOUND, "팔레트 색상을 찾을 수 없습니다.");
    };
    let Ok(Json(val)) = body else {
        return bad_req("JSON 요청 본문이 필요합니다.");
    };
    let Some(obj) = val.as_object() else {
        return bad_req("JSON 객체가 필요합니다.");
    };
    for k in obj.keys() {
        if !matches!(k.as_str(), "light" | "dark") {
            return bad_req("허용되지 않은 입력 키가 있습니다.");
        }
    }
    if obj.is_empty() {
        return bad_req("변경할 색상이 필요합니다.");
    }

    let light_opt = match obj.get("light") {
        None => None,
        Some(v) => match v.as_str().and_then(palette::norm_color) {
            Some(c) => Some(c),
            None => {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(json!({ "error": "라이트 색상은 #RRGGBB 형태여야 합니다.", "reason": "bad_light" })),
                )
                    .into_response();
            }
        },
    };
    let dark_opt = match obj.get("dark") {
        None => None,
        Some(v) => match v.as_str().and_then(palette::norm_color) {
            Some(c) => Some(c),
            None => {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(json!({ "error": "다크 색상은 #RRGGBB 형태여야 합니다.", "reason": "bad_dark" })),
                )
                    .into_response();
            }
        },
    };

    let pool = state.db.pool();
    let mut tx = match pool.begin().await {
        Ok(t) => t,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "색상을 수정하지 못했습니다."),
    };
    let _ = sqlx::query("SELECT pg_advisory_xact_lock(hashtext('community.palettes'))")
        .execute(&mut *tx)
        .await;

    let existing = match sqlx::query_as::<_, DbPaletteRow>(
        "SELECT id, name, light_hex, dark_hex, created_at, updated_at \
           FROM community.palettes WHERE id = $1 AND removed_at IS NULL FOR UPDATE",
    )
    .bind(palette_id)
    .fetch_optional(&mut *tx)
    .await
    {
        Ok(Some(r)) => r,
        Ok(None) => {
            let _ = tx.rollback().await;
            return json_err(StatusCode::NOT_FOUND, "팔레트 색상을 찾을 수 없습니다.");
        }
        Err(err) => {
            let _ = tx.rollback().await;
            if is_palette_unavailable(&err) {
                return (
                    StatusCode::SERVICE_UNAVAILABLE,
                    Json(json!({ "error": "팔레트 기능을 사용할 수 없습니다.", "reason": "palette_unavailable" })),
                )
                    .into_response();
            }
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
        }
    };

    let new_light = light_opt.unwrap_or_else(|| existing.light_hex.clone());
    let new_dark = dark_opt.unwrap_or_else(|| existing.dark_hex.clone());

    let updated_at: DateTime<Utc> = match sqlx::query_scalar(
        "UPDATE community.palettes \
            SET light_hex = $2, dark_hex = $3, updated_at = now(), updated_by = $4 \
          WHERE id = $1 AND removed_at IS NULL \
          RETURNING updated_at",
    )
    .bind(palette_id)
    .bind(&new_light)
    .bind(&new_dark)
    .bind(session.user.id)
    .fetch_one(&mut *tx)
    .await
    {
        Ok(ts) => ts,
        Err(_) => {
            let _ = tx.rollback().await;
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "색상을 수정하지 못했습니다.");
        }
    };

    if tx.commit().await.is_err() {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "색상을 수정하지 못했습니다.");
    }

    audit_community(
        &state,
        &ctx,
        Some(&session.user),
        "palette.update",
        Some("palette"),
        Some(palette_id),
        Some(&existing.name),
        "allow",
        None,
        Some(&json!({ "name": existing.name, "light": new_light, "dark": new_dark })),
        "사용자 정의 팔레트 색상 수정",
    )
    .await;

    let ver = match live_palette_rows(pool).await {
        Ok((_, sorted)) => palette::version(&sorted),
        Err(_) => palette::version(&[]),
    };

    (
        StatusCode::OK,
        Json(json!({
            "palette": {
                "id": palette_id,
                "name": existing.name,
                "light": new_light,
                "dark": new_dark,
                "created_at": existing.created_at.to_rfc3339(),
                "updated_at": updated_at.to_rfc3339(),
            },
            "version": ver,
        })),
    )
        .into_response()
}

/// `DELETE /community/api/palettes/{id}` — Soft-deletes a custom palette color (`UPDATE removed_at, removed_by`).
pub async fn palettes_remove(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(id_str): AxumPath<String>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "role:Admin",
        "DELETE /api/palettes/{id}",
        false,
        true,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let Some(palette_id) = parse_pos_num(&id_str) else {
        return json_err(StatusCode::NOT_FOUND, "팔레트 색상을 찾을 수 없습니다.");
    };

    let pool = state.db.pool();
    let removed_name: Option<String> = match sqlx::query_scalar(
        "UPDATE community.palettes \
            SET removed_at = now(), removed_by = $2 \
          WHERE id = $1 AND removed_at IS NULL \
          RETURNING name",
    )
    .bind(palette_id)
    .bind(session.user.id)
    .fetch_optional(pool)
    .await
    {
        Ok(r) => r,
        Err(err) => {
            if is_palette_unavailable(&err) {
                return (
                    StatusCode::SERVICE_UNAVAILABLE,
                    Json(json!({ "error": "팔레트 기능을 사용할 수 없습니다.", "reason": "palette_unavailable" })),
                )
                    .into_response();
            }
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "색상을 삭제하지 못했습니다.");
        }
    };

    let Some(name) = removed_name else {
        return json_err(StatusCode::NOT_FOUND, "팔레트 색상을 찾을 수 없습니다.");
    };

    audit_community(
        &state,
        &ctx,
        Some(&session.user),
        "palette.remove",
        Some("palette"),
        Some(palette_id),
        Some(&name),
        "allow",
        None,
        Some(&json!({ "name": name })),
        "사용자 정의 팔레트 색상 삭제",
    )
    .await;

    let ver = match live_palette_rows(pool).await {
        Ok((_, sorted)) => palette::version(&sorted),
        Err(_) => palette::version(&[]),
    };

    (
        StatusCode::OK,
        Json(json!({ "ok": true, "version": ver })),
    )
        .into_response()
}

/// `GET /community/api/embed-domains` — Admin list of live allowed external embed hostnames.
pub async fn embed_domains_list(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let _session = match require_community(
        &state,
        &ctx,
        &headers,
        "role:Admin",
        "GET /api/embed-domains",
        false,
        false,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    #[derive(FromRow)]
    struct DomainRow {
        id: i64,
        host: String,
        added_at: DateTime<Utc>,
        added_by_username: Option<String>,
    }

    let rows = match sqlx::query_as::<_, DomainRow>(
        "SELECT e.id, e.host, e.added_at, u.username AS added_by_username \
           FROM community.embed_domains e \
           LEFT JOIN public.users u ON u.id = e.added_by \
          WHERE e.removed_at IS NULL \
          ORDER BY e.id ASC",
    )
    .fetch_all(state.db.pool())
    .await
    {
        Ok(r) => r,
        Err(_) => {
            return json_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "임베드 허용 목록을 불러오지 못했습니다.",
            );
        }
    };

    let domains: Vec<Value> = rows
        .into_iter()
        .map(|r| {
            json!({
                "id": r.id,
                "host": r.host,
                "added_at": r.added_at.to_rfc3339(),
                "added_by": r.added_by_username,
            })
        })
        .collect();

    (
        StatusCode::OK,
        Json(json!({
            "domains": domains,
            "max": EMBED_MAX_DOMAINS,
        })),
    )
        .into_response()
}

/// `POST /community/api/embed-domains` — Admin adds a validated external embed hostname (max 20, non-self).
pub async fn embed_domains_add(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    body: Result<Json<Value>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "role:Admin",
        "POST /api/embed-domains",
        false,
        true,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let Ok(Json(val)) = body else {
        return bad_req("JSON 요청 본문이 필요합니다.");
    };
    let Some(obj) = val.as_object() else {
        return bad_req("JSON 객체가 필요합니다.");
    };
    if obj.keys().any(|k| k != "host") {
        return bad_req("허용되지 않은 입력 키가 있습니다.");
    }
    let Some(raw_host) = obj.get("host").and_then(Value::as_str) else {
        return bad_req("호스트 이름이 필요합니다.");
    };
    let host = raw_host.trim().to_ascii_lowercase();
    if !is_embed_host(&host) {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": "호스트 이름만 적습니다 — 예: www.youtube.com (https·경로·포트·IP·와일드카드 없이, 국제 도메인은 xn-- 형태)",
                "reason": "bad_host",
            })),
        )
            .into_response();
    }
    if is_self_embed_host(&host, &state.config.app_url, &headers) {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": "이 사이트 자신(과 그 상위·하위 도메인)은 임베드 허용 목록에 넣을 수 없습니다",
                "reason": "self_host",
            })),
        )
            .into_response();
    }

    let pool = state.db.pool();
    let mut tx = match pool.begin().await {
        Ok(t) => t,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "도메인을 추가하지 못했습니다."),
    };
    let _ = sqlx::query("SELECT pg_advisory_xact_lock(hashtext('community.embed_domains'))")
        .execute(&mut *tx)
        .await;

    #[derive(FromRow)]
    struct CntRow {
        n: i64,
        same: i64,
    }
    let cnt = match sqlx::query_as::<_, CntRow>(
        "SELECT count(*)::bigint AS n, \
                count(*) FILTER (WHERE e.host = $1)::bigint AS same \
           FROM community.embed_domains e WHERE e.removed_at IS NULL",
    )
    .bind(&host)
    .fetch_one(&mut *tx)
    .await
    {
        Ok(c) => c,
        Err(_) => {
            let _ = tx.rollback().await;
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "도메인을 추가하지 못했습니다.");
        }
    };

    if cnt.same > 0 {
        let _ = tx.rollback().await;
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "이미 허용 목록에 있습니다", "reason": "exists" })),
        )
            .into_response();
    }
    if cnt.n >= EMBED_MAX_DOMAINS {
        let _ = tx.rollback().await;
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": format!("허용 목록은 {}개까지입니다", EMBED_MAX_DOMAINS),
                "reason": "too_many_domains",
            })),
        )
            .into_response();
    }

    #[derive(FromRow)]
    struct NewDomain {
        id: i64,
        added_at: DateTime<Utc>,
    }
    let inserted = match sqlx::query_as::<_, NewDomain>(
        "INSERT INTO community.embed_domains (host, added_by) VALUES ($1, $2) RETURNING id, added_at",
    )
    .bind(&host)
    .bind(session.user.id)
    .fetch_one(&mut *tx)
    .await
    {
        Ok(r) => r,
        Err(err) => {
            let _ = tx.rollback().await;
            if sql_error_code(&err).as_deref() == Some("23505") {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(json!({ "error": "이미 허용 목록에 있습니다", "reason": "exists" })),
                )
                    .into_response();
            }
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "도메인을 추가하지 못했습니다.");
        }
    };

    if tx.commit().await.is_err() {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "도메인을 추가하지 못했습니다.");
    }

    audit_community(
        &state,
        &ctx,
        Some(&session.user),
        "embed.domain_add",
        Some("embed_domain"),
        Some(inserted.id),
        Some(&host),
        "allow",
        None,
        Some(&json!({ "host": host })),
        "임베드 허용 도메인 추가",
    )
    .await;

    (
        StatusCode::CREATED,
        Json(json!({
            "domain": {
                "id": inserted.id,
                "host": host,
                "added_at": inserted.added_at.to_rfc3339(),
            }
        })),
    )
        .into_response()
}

/// `DELETE /community/api/embed-domains/{id}` — Soft-deletes an embed host (`UPDATE removed_at, removed_by`).
pub async fn embed_domains_remove(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(id_str): AxumPath<String>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "role:Admin",
        "DELETE /api/embed-domains/{id}",
        false,
        true,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let Some(domain_id) = parse_pos_num(&id_str) else {
        return json_err(StatusCode::NOT_FOUND, "도메인을 찾을 수 없습니다.");
    };

    let host: Option<String> = match sqlx::query_scalar(
        "UPDATE community.embed_domains \
            SET removed_at = now(), removed_by = $2 \
          WHERE id = $1 AND removed_at IS NULL \
          RETURNING host",
    )
    .bind(domain_id)
    .bind(session.user.id)
    .fetch_optional(state.db.pool())
    .await
    {
        Ok(r) => r,
        Err(_) => {
            return json_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "도메인을 삭제하지 못했습니다.",
            );
        }
    };

    let Some(removed_host) = host else {
        return json_err(StatusCode::NOT_FOUND, "도메인을 찾을 수 없습니다.");
    };

    audit_community(
        &state,
        &ctx,
        Some(&session.user),
        "embed.domain_remove",
        Some("embed_domain"),
        Some(domain_id),
        Some(&removed_host),
        "allow",
        None,
        Some(&json!({ "host": removed_host })),
        "임베드 허용 도메인 삭제",
    )
    .await;

    (StatusCode::OK, Json(json!({ "ok": true }))).into_response()
}

/// Computes `Authz::levelsReadByAllWriters()` directly from `public.permissions`.
async fn levels_read_by_all_writers(pool: &PgPool) -> Result<Vec<String>, sqlx::Error> {
    #[derive(FromRow)]
    struct Row {
        role: String,
        access_level: String,
        can_read: bool,
    }
    let rows = sqlx::query_as::<_, Row>(
        "SELECT role, access_level, can_read FROM permissions WHERE can_read = true",
    )
    .fetch_all(pool)
    .await?;

    let writer_roles: Vec<&str> = [ROLE_ADMIN, ROLE_MANAGER, ROLE_EMPLOYEE, ROLE_GUEST]
        .into_iter()
        .filter(|r| can_community_write(r))
        .collect();
    let mut by_role: HashMap<String, HashSet<String>> = HashMap::new();
    for r in rows {
        if r.can_read {
            by_role.entry(r.role).or_default().insert(r.access_level);
        }
    }

    let mut out = Vec::new();
    for lvl in ["public", "internal", "admin-only"] {
        if writer_roles
            .iter()
            .all(|role| by_role.get(*role).is_some_and(|set| set.contains(lvl)))
        {
            out.push(lvl.to_string());
        }
    }
    Ok(out)
}

/// `GET /community/api/admin/popular` — Top 20 company-wide readable documents over the last 30 days.
pub async fn admin_popular(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "role:Admin",
        "GET /api/admin/popular",
        false,
        false,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let pool = state.db.pool();
    let open_levels = match levels_read_by_all_writers(pool).await {
        Ok(l) => l,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "인기 문서를 불러오지 못했습니다."),
    };

    #[derive(FromRow)]
    struct PopRow {
        public_id: Uuid,
        title: String,
        icon: Option<String>,
        space_kind: String,
        views: i64,
        readers: i64,
    }

    let rows = match sqlx::query_as::<_, PopRow>(
        "SELECT p.public_id, p.title, p.icon, s.kind AS space_kind, \
                count(*)::bigint AS views, \
                count(DISTINCT v.user_id)::bigint AS readers \
           FROM community.page_views v \
           JOIN community.pages p ON p.id = v.page_id \
           JOIN community.spaces s ON s.id = p.space_id \
           JOIN public.users viewer ON viewer.id = v.user_id \
           LEFT JOIN community.spaces pb ON pb.id = p.published_board_id \
          WHERE v.day > current_date - $1 \
            AND p.deleted_at IS NULL \
            AND p.purged_at IS NULL \
            AND viewer.username NOT LIKE 'qa\\_%' \
            AND viewer.username NOT LIKE 'claude\\_%' \
            AND ( \
                  (s.kind = 'personal' \
                   AND (p.visibility = 'internal' OR (p.visibility = 'published' AND p.published_from = 'internal'))) \
               OR (s.kind = 'personal' AND p.visibility = 'published' AND p.hidden_at IS NULL AND pb.kind = 'board' \
                   AND pb.access_level = ANY($3)) \
               OR (s.kind = 'board' AND p.hidden_at IS NULL AND s.access_level = ANY($3)) \
                ) \
          GROUP BY p.id, p.public_id, p.title, p.icon, s.kind \
          ORDER BY count(*) DESC, count(DISTINCT v.user_id) DESC, p.id DESC \
          LIMIT $2",
    )
    .bind(POPULAR_DAYS)
    .bind(POPULAR_LIMIT)
    .bind(&open_levels)
    .fetch_all(pool)
    .await
    {
        Ok(r) => r,
        Err(_) => {
            return json_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "인기 문서를 불러오지 못했습니다.",
            );
        }
    };

    let pages: Vec<Value> = rows
        .into_iter()
        .map(|r| {
            let pid = r.public_id.to_string();
            json!({
                "id": pid,
                "title": r.title,
                "icon": r.icon,
                "space_kind": r.space_kind,
                "views": r.views,
                "readers": r.readers,
                "url": format!("/community/p/{pid}"),
            })
        })
        .collect();

    audit_community(
        &state,
        &ctx,
        Some(&session.user),
        "page.popular",
        Some("system"),
        None,
        Some("community.page_views"),
        "allow",
        None,
        Some(&json!({ "days": POPULAR_DAYS, "rows": pages.len() })),
        "인기 문서 조회",
    )
    .await;

    (
        StatusCode::OK,
        Json(json!({
            "pages": pages,
            "days": POPULAR_DAYS,
            "limit": POPULAR_LIMIT,
        })),
    )
        .into_response()
}

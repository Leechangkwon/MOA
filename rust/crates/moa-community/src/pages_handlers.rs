use std::collections::{HashMap, HashSet};
use std::io::{Cursor, Write as _};

use axum::extract::{Extension, Path as AxumPath, Query, State};
use axum::http::header::{CACHE_CONTROL, CONTENT_DISPOSITION, CONTENT_TYPE, X_CONTENT_TYPE_OPTIONS};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use chrono::{DateTime, Datelike, Duration, NaiveDate, Utc};
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::Sha256;
use sqlx::{Postgres, QueryBuilder};
use uuid::Uuid;
use zip::write::SimpleFileOptions;
use zip::ZipWriter;

use moa_core::authz::{can_community_write, ROLE_GUEST};
use moa_core::search_text::{index_text, like_pattern, query_terms, tsquery};
use moa_core::RequestContext;
use moa_db::models::UserRow;

use crate::context::{
    audit_community, bad_req, clean_opt_text, is_background_request, json_err, parse_uuid_str,
    require_community, CommunityState,
};
use crate::save_doc::{community_save_doc_in_tx, SaveDocInput, SaveDocOptions};
use crate::shared_sql::{
    community_attachment_wide, community_authz, community_backlinks, community_breadcrumb,
    community_children, community_descendants_differ, community_descendants_wider,
    community_file_refs_ok, community_mask_anon_page, community_move_shape,
    community_next_position, community_page_depth, community_page_is_anon, community_page_row,
    community_page_row_nodoc, community_page_shares, community_page_tags, community_record_read,
    community_record_recent, community_record_view, community_rewrite_derived,
    community_run_without_jit, community_search_pages_where, community_space_gate,
    community_space_row, community_visible_pages_where, doc, effective_share_viewer_id,
    ensure_personal_space, ensure_team_space, load_user_permissions, push_board_read_sql,
    push_share_rank_join, AssigneeCandidateRow, PageRow, SpaceRow,
};
use crate::shell_views::{
    build_doc_render_ctx, render_doc_html, render_doc_markdown, MAX_EXPORT_BYTES,
};

type HmacSha256 = Hmac<Sha256>;

const VALID_GUIDE_CONTEXTS: &[&str] = &[
    "overview",
    "threads",
    "workspace",
    "files",
    "account",
    "messenger",
    "composer",
    "story",
    "travel",
    "today",
];

// ─────────────────────────────────────────────────────────────────────────────
// 1. space_me (GET /api/me/space)
// ─────────────────────────────────────────────────────────────────────────────

/// Ensures and returns the signed-in member's personal space (`GET /api/me/space`).
pub async fn space_me(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.read",
        "GET /api/me/space",
        false,
        false,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    if !can_community_write(&session.user.role) {
        return (StatusCode::OK, Json(json!({ "space": Value::Null }))).into_response();
    }

    match ensure_personal_space(state.db.pool(), &session.user).await {
        Ok((space, created)) => {
            if created {
                audit_community(
                    &state,
                    &ctx,
                    Some(&session.user),
                    "space.create",
                    Some("space"),
                    Some(space.id),
                    Some(&space.name),
                    "allow",
                    None,
                    Some(&json!({ "kind": "personal" })),
                    "개인 공간 자동 생성",
                )
                .await;
            }
            (StatusCode::OK, Json(json!({ "space": space }))).into_response()
        }
        Err(e) => {
            tracing::error!("space_me failed: {e}");
            json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류")
        }
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// 2. draft_key (GET /api/me/draft-key)
// ─────────────────────────────────────────────────────────────────────────────

/// Derives a per-user client draft encryption key via HMAC-SHA256 (`GET /api/me/draft-key`).
pub async fn draft_key(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.read",
        "GET /api/me/draft-key",
        false,
        false,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let secret = state.config.app_secret.as_bytes();
    if secret.len() < 32 {
        return json_err(
            StatusCode::SERVICE_UNAVAILABLE,
            "임시 저장 키를 발급할 수 없습니다",
        );
    }

    let Ok(mut mac) = HmacSha256::new_from_slice(secret) else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    };
    let msg = format!("qaredi-draft-key:v1:{}", session.user.id);
    mac.update(msg.as_bytes());
    let key = URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes());

    (StatusCode::OK, Json(json!({ "v": 1, "key": key }))).into_response()
}

// ─────────────────────────────────────────────────────────────────────────────
// 3. spaces_list (GET /api/spaces)
// ─────────────────────────────────────────────────────────────────────────────

/// Lists personal, team, shared, and board spaces readable by the caller (`GET /api/spaces`).
pub async fn spaces_list(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.read",
        "GET /api/spaces",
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
    let perms = match load_user_permissions(pool, &session.user.role).await {
        Ok(p) => p,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    if can_community_write(&session.user.role) {
        let _ = ensure_personal_space(pool, &session.user).await;
        if let Some(tid) = session.user.team_id {
            let _ = ensure_team_space(pool, tid, session.user.id).await;
        }
    }

    let mut qb: QueryBuilder<'_, Postgres> = QueryBuilder::new(
        "SELECT id, kind, owner_user_id, team_id, name, description, access_level, \
                notice, board_kind, area, is_active, web_publish_allowed, post_count, \
                created_by, created_at, updated_at \
         FROM community.spaces b WHERE (",
    );
    qb.push("(b.kind = 'personal' AND b.owner_user_id = ");
    qb.push_bind(session.user.id);
    qb.push(")");
    if let Some(tid) = session.user.team_id {
        qb.push(" OR (b.kind = 'team' AND b.team_id = ");
        qb.push_bind(tid);
        qb.push(")");
    }
    qb.push(" OR (b.kind = 'board' AND ");
    push_board_read_sql(&mut qb, "b", &session.user, &perms);
    qb.push(")) ORDER BY CASE b.kind WHEN 'personal' THEN 0 WHEN 'team' THEN 1 ELSE 2 END, b.notice DESC, b.id ASC");

    match qb.build_query_as::<SpaceRow>().fetch_all(pool).await {
        Ok(spaces) => (StatusCode::OK, Json(json!({ "spaces": spaces }))).into_response(),
        Err(e) => {
            tracing::error!("space_me failed: {e}");
            json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류")
        }
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// 4. pages_list (GET /api/pages)
// ─────────────────────────────────────────────────────────────────────────────

#[derive(Debug, Deserialize)]
pub struct PagesListQuery {
    pub space_id: Option<i64>,
    pub parent_id: Option<String>,
    pub q: Option<String>,
    pub status: Option<String>,
    pub tag: Option<String>,
    pub sort: Option<String>,
    pub limit: Option<i64>,
    pub offset: Option<i64>,
}

/// Lists or searches visible pages (`GET /api/pages`) using `SET LOCAL jit = off`.
pub async fn pages_list(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Query(query): Query<PagesListQuery>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.read",
        "GET /api/pages",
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
    let perms = match load_user_permissions(pool, &session.user.role).await {
        Ok(p) => p,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    if let Some(sid) = query.space_id {
        match community_space_gate(pool, sid, &session.user, &perms).await {
            Ok((Some(_), true, _)) => {}
            Ok((Some(_), false, reason)) => return json_err(StatusCode::FORBIDDEN, reason),
            Ok((None, _, _)) => return json_err(StatusCode::NOT_FOUND, "공간을 찾을 수 없습니다"),
            Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
        }
    }

    let parent_filter: Option<Option<i64>> = match query.parent_id.as_deref().map(str::trim) {
        None | Some("") => None,
        Some("root") | Some("null") => Some(None),
        Some(raw) => {
            let Some(u) = parse_uuid_str(raw) else {
                return bad_req("parent_id 형식이 올바르지 않습니다");
            };
            match community_page_row_nodoc(pool, u, &session.user).await {
                Ok(Some(pr)) => Some(Some(pr.id)),
                Ok(None) => return json_err(StatusCode::NOT_FOUND, "상위 문서를 찾을 수 없습니다"),
                Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
            }
        }
    };

    let limit = query.limit.unwrap_or(50).clamp(1, 200);
    let offset = query.offset.unwrap_or(0).max(0);
    let is_search = query
        .q
        .as_deref()
        .map(str::trim)
        .is_some_and(|s| !s.is_empty());
    let viewer = session.user.clone();

    let rows_res = community_run_without_jit(pool, |mut tx| async move {
        let mut qb: QueryBuilder<'_, Postgres> = QueryBuilder::new(
            "SELECT p.id, p.public_id, p.space_id, p.parent_page_id, p.position, \
                    p.title, p.icon, p.font, p.small_text, p.full_width, p.visibility, \
                    NULL::jsonb AS doc, p.doc_version, p.plain_text, p.block_count, \
                    p.author_id, p.last_edited_by, p.created_at, p.updated_at, \
                    p.deleted_at, p.deleted_by, p.purge_after, p.view_count, \
                    p.status, p.assignee_id, p.due_date, p.start_date, \
                    p.database_id, p.properties, p.purged_at, \
                    p.published_board_id, p.published_from, p.published_at, p.published_by, \
                    p.hidden_at, p.hidden_by, p.resolved, \
                    p.verified_by, p.verified_at, p.verify_expires_at, p.page_kind, \
                    p.form_view_id, p.form_anonymous, p.public_form_response, \
                    p.external_key, p.external_missing, p.external_connector_id, \
                    aip.version AS ai_allowed_version, \
                    s.kind AS space_kind, s.owner_user_id AS space_owner_user_id, s.team_id AS space_team_id, \
                    s.name AS space_name, s.access_level AS space_access_level, s.notice AS space_notice, \
                    s.board_kind AS space_board_kind, s.area AS space_area, s.is_active AS space_is_active, \
                    s.web_publish_allowed AS web_publish_allowed, \
                    owner.team_id AS owner_team_id, owner.username AS owner_username, owner.display_name AS owner_display_name, \
                    author.username AS author_username, author.display_name AS author_display_name, author.team_id AS author_team_id, \
                    editor.username AS editor_username, editor.display_name AS editor_display_name, \
                    assignee.username AS assignee_username, assignee.display_name AS assignee_display_name, \
                    verifier.username AS verifier_username, verifier.display_name AS verifier_display_name, \
                    CASE WHEN p.verified_at IS NULL THEN 'none' WHEN p.verify_expires_at IS NOT NULL AND p.verify_expires_at <= now() THEN 'expired' ELSE 'verified' END AS verify_state, \
                    pb.kind AS pub_kind, pb.access_level AS pub_access_level, pb.team_id AS pub_team_id, \
                    pb.name AS pub_name, pb.is_active AS pub_is_active, pb.board_kind AS pub_board_kind, pb.area AS pub_area, \
                    dbself.id AS db_self_id, dbself.public_id AS db_self_public_id, \
                    dbself.schema AS db_self_schema, dbself.views AS db_self_views, \
                    dbself.purpose AS db_self_purpose, dbself.color AS db_self_color, \
                    NULL::uuid AS db_row_public_id, NULL::uuid AS db_row_page_public_id, \
                    NULL::text AS db_row_title, NULL::jsonb AS db_row_schema, NULL::text AS db_row_purpose, \
                    COALESCE(sr.share_rank, 0)::int AS share_rank, \
                    sr.share_level AS share_level, sr.share_user_id AS share_user_id, \
                    COALESCE(sr.form_direct_share, false) AS form_direct_share, \
                    (pf.page_id IS NOT NULL) AS is_favorite \
             FROM community.pages p \
             JOIN community.spaces s ON s.id = p.space_id \
             LEFT JOIN public.users owner ON owner.id = s.owner_user_id \
             LEFT JOIN public.users author ON author.id = p.author_id \
             LEFT JOIN public.users editor ON editor.id = p.last_edited_by \
             LEFT JOIN public.users assignee ON assignee.id = p.assignee_id \
             LEFT JOIN public.users verifier ON verifier.id = p.verified_by \
             LEFT JOIN community.spaces pb ON pb.id = p.published_board_id \
             LEFT JOIN community.databases dbself ON dbself.page_id = p.id \
             LEFT JOIN community.ai_page_permissions aip ON aip.page_id = p.id \
             LEFT JOIN community.page_favorites pf ON pf.page_id = p.id AND pf.user_id = ",
        );
        qb.push_bind(effective_share_viewer_id(&viewer));
        push_share_rank_join(&mut qb, effective_share_viewer_id(&viewer));
        qb.push(" WHERE p.deleted_at IS NULL AND p.database_id IS NULL AND ");

        if is_search {
            community_search_pages_where(&mut qb, &viewer, &perms);
        } else {
            community_visible_pages_where(&mut qb, &viewer, &perms);
        }

        if let Some(sid) = query.space_id {
            qb.push(" AND (p.space_id = ");
            qb.push_bind(sid);
            qb.push(" OR (p.visibility = 'published' AND p.published_board_id = ");
            qb.push_bind(sid);
            qb.push(" AND p.hidden_at IS NULL))");
        }
        if let Some(pf) = parent_filter {
            match pf {
                None => {
                    qb.push(" AND p.parent_page_id IS NULL");
                }
                Some(pid) => {
                    qb.push(" AND p.parent_page_id = ");
                    qb.push_bind(pid);
                }
            }
        }
        if let Some(st) = query.status.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            if st == "none" {
                qb.push(" AND p.status IS NULL");
            } else if doc::is_valid_status(st) {
                qb.push(" AND p.status = ");
                qb.push_bind(st.to_string());
            }
        }
        if let Some(tg) = query.tag.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            qb.push(" AND EXISTS(SELECT 1 FROM community.page_tags pt WHERE pt.page_id = p.id AND lower(pt.tag) = lower(");
            qb.push_bind(tg.to_string());
            qb.push("))");
        }
        if let Some(raw_q) = query.q.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            let terms = query_terms(raw_q);
            let tsq = tsquery(&terms);
            let like = like_pattern(raw_q);
            qb.push(" AND (");
            if let Some(ts) = tsq {
                qb.push("p.search_tsv @@ to_tsquery('simple', ");
                qb.push_bind(ts);
                qb.push(") OR ");
            }
            qb.push("p.title ILIKE ");
            qb.push_bind(like.clone());
            qb.push(" ESCAPE '#' OR p.plain_text ILIKE ");
            qb.push_bind(like);
            qb.push(" ESCAPE '#')");
        }

        match query.sort.as_deref() {
            Some("updated") => {
                qb.push(" ORDER BY p.updated_at DESC, p.id DESC");
            }
            Some("views") => {
                qb.push(" ORDER BY p.view_count DESC, p.id DESC");
            }
            Some("created") => {
                qb.push(" ORDER BY p.created_at DESC, p.id DESC");
            }
            _ => {
                if is_search {
                    qb.push(" ORDER BY p.updated_at DESC, p.id DESC");
                } else {
                    qb.push(" ORDER BY p.position ASC, p.id ASC");
                }
            }
        };
        qb.push(" LIMIT ");
        qb.push_bind(limit);
        qb.push(" OFFSET ");
        qb.push_bind(offset);

        let rows = qb.build_query_as::<PageRow>().fetch_all(&mut *tx).await?;
        Ok((rows, tx))
    })
    .await;

    let rows = match rows_res {
        Ok(r) => r,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let items: Vec<Value> = rows
        .into_iter()
        .map(|mut r| {
            if community_page_is_anon(&r) {
                community_mask_anon_page(&mut r, &session.user);
            }
            page_summary_json(&r, &session.user)
        })
        .collect();

    (StatusCode::OK, Json(json!({ "pages": items }))).into_response()
}

fn page_summary_json(r: &PageRow, viewer: &UserRow) -> Value {
    let (can_edit, _) = community_authz::decide_page_change(viewer, r);
    let (can_manage, _) = community_authz::decide_page_manage(viewer, r);
    let excerpt: String = r.plain_text.chars().take(doc::MAX_EXCERPT_CHARS).collect();
    json!({
        "id": r.public_id,
        "space_id": r.space_id,
        "space_name": r.space_name,
        "space_kind": r.space_kind,
        "title": r.title,
        "icon": r.icon,
        "visibility": r.visibility,
        "status": r.status,
        "due_date": r.due_date,
        "start_date": r.start_date,
        "page_kind": r.page_kind,
        "position": r.position,
        "doc_version": r.doc_version,
        "block_count": r.block_count,
        "view_count": r.view_count,
        "resolved": r.resolved,
        "is_favorite": r.is_favorite,
        "excerpt": excerpt,
        "author_username": r.author_username,
        "author_display_name": r.author_display_name,
        "can_edit": can_edit,
        "can_manage": can_manage,
        "created_at": r.created_at,
        "updated_at": r.updated_at,
    })
}

// ─────────────────────────────────────────────────────────────────────────────
// 5. pages_create (POST /api/pages)
// ─────────────────────────────────────────────────────────────────────────────

#[derive(Debug, Deserialize)]
pub struct PageCreateBody {
    pub space_id: Option<i64>,
    pub parent_id: Option<String>,
    pub title: Option<String>,
    pub icon: Option<String>,
    pub font: Option<String>,
    pub visibility: Option<String>,
    pub doc: Option<Value>,
    pub status: Option<String>,
    pub due_date: Option<NaiveDate>,
    pub page_kind: Option<String>,
    pub database: Option<bool>,
    pub preset: Option<String>,
    pub my_tasks: Option<bool>,
    pub due: Option<NaiveDate>,
    pub properties: Option<Value>,
    pub template_id: Option<String>,
}

/// Creates a new page in a personal, team, or board space (`POST /api/pages`).
pub async fn pages_create(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Json(body): Json<PageCreateBody>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.write",
        "POST /api/pages",
        false,
        true,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let pool = state.db.pool();
    let space = if let Some(sid) = body.space_id {
        match community_space_row(pool, sid).await {
            Ok(Some(s)) => s,
            Ok(None) => return json_err(StatusCode::NOT_FOUND, "공간을 찾을 수 없습니다"),
            Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
        }
    } else {
        match ensure_personal_space(pool, &session.user).await {
            Ok((s, _)) => s,
            Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
        }
    };

    let (ok, reason) = community_authz::decide_space_create_page(&session.user, &space);
    if !ok {
        return json_err(StatusCode::FORBIDDEN, reason);
    }

    let parent_row = if let Some(pid_raw) = body.parent_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        if space.kind == "board" {
            return bad_req("게시판에는 하위 페이지를 만들 수 없습니다");
        }
        let Some(pid_uuid) = parse_uuid_str(pid_raw) else {
            return bad_req("parent_id 형식이 올바르지 않습니다");
        };
        let p = match community_page_row_nodoc(pool, pid_uuid, &session.user).await {
            Ok(Some(r)) => r,
            Ok(None) => return json_err(StatusCode::NOT_FOUND, "상위 페이지를 찾을 수 없습니다"),
            Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
        };
        if p.space_id != space.id || p.database_id.is_some() {
            return bad_req("같은 공간의 일반 페이지 아래에만 만들 수 있습니다");
        }
        let (pok, preason) = community_authz::decide_page_change(&session.user, &p);
        if !pok {
            return json_err(StatusCode::FORBIDDEN, preason);
        }
        match community_page_depth(pool, Some(p.id)).await {
            Ok(d) if d >= 8 => return bad_req("페이지 깊이 한도(8단계)를 넘었습니다"),
            Ok(_) => {}
            Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
        }
        Some(p)
    } else {
        None
    };

    let visibility = match space.kind.as_str() {
        "team" => "team".to_string(),
        "board" => "internal".to_string(),
        _ => {
            let req_vis = body.visibility.as_deref().unwrap_or("private");
            if !community_authz::is_valid_visibility(req_vis) {
                return bad_req("공개 범위가 올바르지 않습니다");
            }
            if let Some(par) = parent_row.as_ref() {
                let pvis = community_authz::base_visibility(par).unwrap_or("private");
                if !community_authz::fits_under_parent(req_vis, pvis) {
                    return bad_req("하위 페이지는 상위 페이지보다 넓게 열 수 없습니다");
                }
            }
            req_vis.to_string()
        }
    };

    let title = clean_opt_text(
        body.title.as_deref().map(|s| Value::String(s.to_string())).as_ref(),
        doc::MAX_TITLE_CHARS,
        false,
    )
    .unwrap_or_else(|| doc::DEFAULT_TITLE.to_string());

    let icon = match body.icon.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(ic) if doc::is_valid_icon(ic) => Some(ic.to_string()),
        Some(_) => return bad_req("아이콘이 올바르지 않습니다"),
        None => None,
    };

    let font = body.font.as_deref().unwrap_or("default");
    if !doc::is_valid_font(font) {
        return bad_req("글꼴이 올바르지 않습니다");
    }

    if let Some(st) = body.status.as_deref() {
        if !doc::is_valid_status(st) {
            return bad_req("상태 값이 올바르지 않습니다");
        }
    }

    let page_kind = body.page_kind.as_deref().unwrap_or("page");
    if !matches!(page_kind, "page" | "procedure" | "dashboard") {
        return bad_req("page_kind 값이 올바르지 않습니다");
    }

    let doc_val = match body.doc {
        Some(d) => {
            if let Err(code) = doc::validate_doc(&d) {
                return bad_req(code);
            }
            d
        }
        None => doc::empty_doc(),
    };

    let extracted = doc::extract_doc(&doc_val);
    let (tsv_input, _) = index_text(&[&title, &extracted.plain_text]);

    let perms = load_user_permissions(pool, &session.user.role)
        .await
        .unwrap_or_default();
    let is_db_create = body.database == Some(true);
    let preset_project = is_db_create && body.preset.as_deref() == Some("project");
    if body.preset.is_some() && !preset_project {
        return bad_req("preset 값이 올바르지 않습니다");
    }

    let mut parent_db_id: Option<i64> = None;
    let mut row_props_json: Option<Value> = None;
    if let Some(par) = parent_row.as_ref() {
        if let Some(ref db_uuid) = par.db_self_public_id {
            if is_db_create {
                return bad_req("데이터베이스 아래에는 데이터베이스를 만들 수 없습니다");
            }
            if let Ok(Some(db_row)) = crate::db_props::community_db_row(pool, *db_uuid).await {
                parent_db_id = Some(db_row.id);
                let mut tpl_props: Option<Value> = None;
                if let Some(ref tid) = body.template_id {
                    if let Some(tid_uuid) = parse_uuid_str(tid.trim()) {
                        if let Ok(Some(tpl)) = crate::portfolios_templates::fetch_template_row(pool, tid_uuid).await {
                            tpl_props = Some(tpl.properties);
                        }
                    }
                }
                match crate::db_props::prepare_row_properties_for_create(
                    pool,
                    &db_row,
                    par,
                    body.properties.as_ref(),
                    tpl_props.as_ref(),
                    &session.user,
                    &perms,
                )
                .await
                {
                    Ok(cleaned) => {
                        row_props_json = Some(Value::Object(cleaned));
                    }
                    Err((st, _, msg)) => return json_err(st, &msg),
                }
            }
        }
    }

    let project_color = if preset_project {
        crate::db_props::community_project_color_for_space(pool, &session.user, &perms, space.id)
            .await
            .ok()
            .map(str::to_string)
    } else {
        None
    };

    let mut tx = match pool.begin().await {
        Ok(t) => t,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let parent_id = parent_row.as_ref().map(|p| p.id);
    let position = match community_next_position(&mut *tx, space.id, parent_id).await {
        Ok(pos) => pos,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    #[derive(sqlx::FromRow)]
    struct Created {
        id: i64,
        public_id: Uuid,
    }
    let created = match sqlx::query_as::<_, Created>(
        "INSERT INTO community.pages \
         (space_id, parent_page_id, position, title, icon, font, visibility, doc, doc_version, \
          plain_text, search_tsv, block_count, status, due_date, page_kind, database_id, properties, \
          author_id, last_edited_by) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, 1, $9, to_tsvector('simple', $10), $11, $12, $13, $14, $15, $16, $17, $17) \
         RETURNING id, public_id",
    )
    .bind(space.id)
    .bind(parent_id)
    .bind(position)
    .bind(&title)
    .bind(&icon)
    .bind(font)
    .bind(&visibility)
    .bind(&doc_val)
    .bind(&extracted.plain_text)
    .bind(&tsv_input)
    .bind(extracted.block_count as i32)
    .bind(&body.status)
    .bind(body.due_date.or(body.due))
    .bind(page_kind)
    .bind(parent_db_id)
    .bind(&row_props_json)
    .bind(session.user.id)
    .fetch_one(&mut *tx)
    .await
    {
        Ok(c) => c,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    if is_db_create
        && crate::db_props::create_database_in_tx(
            &mut tx,
            created.id,
            session.user.id,
            preset_project,
            project_color.as_deref(),
        )
        .await
        .is_err()
    {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    if community_rewrite_derived(
        &mut tx,
        created.id,
        &extracted.block_rows,
        &extracted.link_refs,
    )
    .await
    .is_err()
    {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    if tx.commit().await.is_err() {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    audit_community(
        &state,
        &ctx,
        Some(&session.user),
        "page.create",
        Some("page"),
        Some(created.id),
        Some(&title),
        "allow",
        None,
        Some(&json!({ "public_id": created.public_id.to_string(), "space_id": space.id })),
        "페이지 만들기",
    )
    .await;

    let row = match community_page_row(pool, created.public_id, &session.user).await {
        Ok(Some(r)) => r,
        _ => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };
    (
        StatusCode::CREATED,
        Json(json!({ "page": page_detail_json(&row, &session.user, Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new()) })),
    )
        .into_response()
}

// ─────────────────────────────────────────────────────────────────────────────
// 6. pages_get (GET /api/pages/{id})
// ─────────────────────────────────────────────────────────────────────────────

/// Reads a full community page with breadcrumbs, children, tags, shares, and backlinks (`GET /api/pages/{id}`).
pub async fn pages_get(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(id_str): AxumPath<String>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.read",
        "GET /api/pages/{id}",
        false,
        false,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let Some(public_id) = parse_uuid_str(&id_str) else {
        return json_err(StatusCode::NOT_FOUND, "페이지를 찾을 수 없습니다");
    };
    let pool = state.db.pool();

    let mut row = match community_page_row(pool, public_id, &session.user).await {
        Ok(Some(r)) => r,
        Ok(None) => return json_err(StatusCode::NOT_FOUND, "페이지를 찾을 수 없습니다"),
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let (ok, reason) = community_authz::decide_page_read(&session.user, &row);
    if !ok {
        audit_community(
            &state,
            &ctx,
            Some(&session.user),
            "page.view",
            Some("page"),
            Some(row.id),
            Some(&row.title),
            "deny",
            Some(reason),
            Some(&json!({ "public_id": public_id.to_string() })),
            "페이지 조회 거부",
        )
        .await;
        return json_err(StatusCode::NOT_FOUND, "페이지를 찾을 수 없습니다");
    }

    if reason == "admin_all" || reason == "board_moderator" {
        audit_community(
            &state,
            &ctx,
            Some(&session.user),
            "page.view",
            Some("page"),
            Some(row.id),
            Some(&row.title),
            "allow",
            None,
            Some(&json!({ "public_id": public_id.to_string(), "granted_by": reason })),
            "관리 권한으로 페이지 조회",
        )
        .await;
    }

    if !is_background_request(&headers) {
        let _ = community_record_view(pool, row.id, session.user.id).await;
        if reason != "admin_all" && reason != "board_moderator" {
            let _ = community_record_recent(pool, row.id, session.user.id).await;
        }
        if row.space_notice {
            let _ = community_record_read(pool, row.id, session.user.id).await;
        }
    }

    if community_page_is_anon(&row) {
        community_mask_anon_page(&mut row, &session.user);
    }

    let perms = load_user_permissions(pool, &session.user.role)
        .await
        .unwrap_or_default();
    let breadcrumbs = community_breadcrumb(pool, &row, &session.user)
        .await
        .unwrap_or_default();
    let children = community_children(pool, row.id, &session.user, &perms)
        .await
        .unwrap_or_default();
    let tags = community_page_tags(pool, row.id).await.unwrap_or_default();
    let shares = if community_authz::decide_page_manage(&session.user, &row).0 {
        community_page_shares(pool, row.id).await.unwrap_or_default()
    } else {
        Vec::new()
    };
    let backlinks = community_backlinks(pool, row.public_id, &session.user)
        .await
        .unwrap_or_default();

    (
        StatusCode::OK,
        Json(json!({
            "page": page_detail_json(
                &row,
                &session.user,
                breadcrumbs,
                children,
                tags,
                shares,
                backlinks,
            )
        })),
    )
        .into_response()
}

fn page_detail_json(
    r: &PageRow,
    viewer: &UserRow,
    breadcrumbs: Vec<crate::shared_sql::BreadcrumbItem>,
    children: Vec<crate::shared_sql::PageSummaryRow>,
    tags: Vec<String>,
    shares: Vec<crate::shared_sql::ShareEntry>,
    backlinks: Vec<crate::shared_sql::BacklinkRow>,
) -> Value {
    let (can_edit, _) = community_authz::decide_page_change(viewer, r);
    let (can_manage, _) = community_authz::decide_page_manage(viewer, r);
    let (can_export, _) = community_authz::decide_page_export(viewer, r);
    let db_obj = r.db_self_public_id.map(|db_uuid| {
        let parsed_schema = crate::db_props::community_db_schema_of(r.db_self_schema.as_ref());
        json!({
            "id": db_uuid.to_string(),
            "schema": parsed_schema,
            "purpose": r.db_self_purpose,
            "can_add_rows": can_edit,
            "can_manage_schema": can_manage,
        })
    });
    json!({
        "id": r.public_id,
        "space_id": r.space_id,
        "space_name": r.space_name,
        "space_kind": r.space_kind,
        "space_area": r.space_area,
        "space_notice": r.space_notice,
        "space_board_kind": r.space_board_kind,
        "space_is_active": r.space_is_active,
        "title": r.title,
        "icon": r.icon,
        "font": r.font,
        "small_text": r.small_text,
        "full_width": r.full_width,
        "visibility": r.visibility,
        "published_from": r.published_from,
        "published_board_id": r.published_board_id,
        "pub_name": r.pub_name,
        "hidden_at": r.hidden_at,
        "resolved": r.resolved,
        "doc": r.doc,
        "doc_version": r.doc_version,
        "block_count": r.block_count,
        "status": r.status,
        "due_date": r.due_date,
        "start_date": r.start_date,
        "page_kind": r.page_kind,
        "verify_state": r.verify_state,
        "verified_at": r.verified_at,
        "verify_expires_at": r.verify_expires_at,
        "verifier_username": r.verifier_username,
        "verifier_display_name": r.verifier_display_name,
        "author_username": r.author_username,
        "author_display_name": r.author_display_name,
        "editor_username": r.editor_username,
        "editor_display_name": r.editor_display_name,
        "assignee_username": r.assignee_username,
        "assignee_display_name": r.assignee_display_name,
        "owner_username": r.owner_username,
        "owner_display_name": r.owner_display_name,
        "is_favorite": r.is_favorite,
        "ai_allowed_version": r.ai_allowed_version,
        "db_self_id": r.db_self_public_id,
        "db_self_purpose": r.db_self_purpose,
        "db_self_schema": r.db_self_schema,
        "db_self_views": r.db_self_views,
        "database": db_obj,
        "db_row_id": r.db_row_public_id,
        "db_row_purpose": r.db_row_purpose,
        "properties": r.properties,
        "external_key": r.external_key,
        "external_missing": r.external_missing,
        "can_edit": can_edit,
        "can_manage": can_manage,
        "can_export": can_export,
        "breadcrumbs": breadcrumbs,
        "children": children,
        "tags": tags,
        "shares": shares,
        "backlinks": backlinks,
        "created_at": r.created_at,
        "updated_at": r.updated_at,
    })
}

// ─────────────────────────────────────────────────────────────────────────────
// 7. pages_update (PATCH /api/pages/{id})
// ─────────────────────────────────────────────────────────────────────────────

#[derive(Debug, Deserialize)]
pub struct PageUpdateBody {
    pub title: Option<String>,
    pub doc: Option<Value>,
    pub doc_version: Option<i32>,
    pub icon: Option<Value>,
    pub font: Option<String>,
    pub small_text: Option<bool>,
    pub full_width: Option<bool>,
    pub summary: Option<String>,
    pub force_snapshot: Option<bool>,
}

/// Updates a page's content (`SaveDoc`) and/or display preferences (`PATCH /api/pages/{id}`).
pub async fn pages_update(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(id_str): AxumPath<String>,
    Json(body): Json<PageUpdateBody>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.write",
        "PATCH /api/pages/{id}",
        false,
        true,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let Some(public_id) = parse_uuid_str(&id_str) else {
        return json_err(StatusCode::NOT_FOUND, "페이지를 찾을 수 없습니다");
    };
    let pool = state.db.pool();
    let current = match community_page_row_nodoc(pool, public_id, &session.user).await {
        Ok(Some(r)) => r,
        Ok(None) => return json_err(StatusCode::NOT_FOUND, "페이지를 찾을 수 없습니다"),
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    if let Some(ref f) = body.font {
        if !doc::is_valid_font(f) {
            return bad_req("글꼴 값이 올바르지 않습니다");
        }
    }
    let next_icon: Option<Option<String>> = match body.icon {
        None => None,
        Some(Value::Null) => Some(None),
        Some(Value::String(ref s)) if s.trim().is_empty() => Some(None),
        Some(Value::String(ref s)) if doc::is_valid_icon(s.trim()) => {
            Some(Some(s.trim().to_string()))
        }
        _ => return bad_req("아이콘이 올바르지 않습니다"),
    };

    let mut tx = match pool.begin().await {
        Ok(t) => t,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    if body.title.is_some() || body.doc.is_some() {
        let Some(dv) = body.doc_version else {
            return bad_req("문서 저장 시 doc_version이 필요합니다");
        };
        if let Err(e) = community_save_doc_in_tx(
            pool,
            &mut tx,
            current.id,
            &session.user,
            SaveDocInput {
                title: body.title,
                doc: body.doc,
                doc_version: dv,
            },
            SaveDocOptions {
                force_snapshot: body.force_snapshot.unwrap_or(false),
                summary: body.summary,
            },
        )
        .await
        {
            return e.into_response();
        }
    } else {
        let (ok, reason) = community_authz::decide_page_change(&session.user, &current);
        if !ok {
            return json_err(StatusCode::FORBIDDEN, reason);
        }
    }

    if next_icon.is_some()
        || body.font.is_some()
        || body.small_text.is_some()
        || body.full_width.is_some()
    {
        let update_icon = next_icon.is_some();
        let icon_val = next_icon.flatten();
        if sqlx::query(
            "UPDATE community.pages \
                SET icon = CASE WHEN $1 THEN $2 ELSE icon END, \
                    font = COALESCE($3, font), \
                    small_text = COALESCE($4, small_text), \
                    full_width = COALESCE($5, full_width), \
                    last_edited_by = $6, \
                    updated_at = now() \
              WHERE id = $7 AND deleted_at IS NULL",
        )
        .bind(update_icon)
        .bind(&icon_val)
        .bind(&body.font)
        .bind(body.small_text)
        .bind(body.full_width)
        .bind(session.user.id)
        .bind(current.id)
        .execute(&mut *tx)
        .await
        .is_err()
        {
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
        }
    }

    if tx.commit().await.is_err() {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    audit_community(
        &state,
        &ctx,
        Some(&session.user),
        "page.update",
        Some("page"),
        Some(current.id),
        Some(&current.title),
        "allow",
        None,
        Some(&json!({ "public_id": public_id.to_string() })),
        "페이지 수정",
    )
    .await;

    let updated = match community_page_row_nodoc(pool, public_id, &session.user).await {
        Ok(Some(r)) => r,
        _ => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };
    (StatusCode::OK, Json(json!({ "page": page_summary_json(&updated, &session.user) }))).into_response()
}

// ─────────────────────────────────────────────────────────────────────────────
// 8. pages_move (POST /api/pages/{id}/move)
// ─────────────────────────────────────────────────────────────────────────────

#[derive(Debug, Deserialize)]
pub struct PageMoveBody {
    pub parent_id: Option<String>,
    pub position: Option<i32>,
}

/// Moves a page within its space (`POST /api/pages/{id}/move`), enforcing cycle and depth <= 8 guards.
pub async fn pages_move(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(id_str): AxumPath<String>,
    Json(body): Json<PageMoveBody>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.write",
        "POST /api/pages/{id}/move",
        false,
        true,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let Some(public_id) = parse_uuid_str(&id_str) else {
        return json_err(StatusCode::NOT_FOUND, "페이지를 찾을 수 없습니다");
    };
    let pool = state.db.pool();
    let row = match community_page_row_nodoc(pool, public_id, &session.user).await {
        Ok(Some(r)) => r,
        Ok(None) => return json_err(StatusCode::NOT_FOUND, "페이지를 찾을 수 없습니다"),
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let parent_row = if let Some(pid_raw) = body.parent_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let Some(pid_uuid) = parse_uuid_str(pid_raw) else {
            return bad_req("parent_id 형식이 올바르지 않습니다");
        };
        let p = match community_page_row_nodoc(pool, pid_uuid, &session.user).await {
            Ok(Some(r)) => r,
            Ok(None) => return json_err(StatusCode::NOT_FOUND, "대상 상위 페이지를 찾을 수 없습니다"),
            Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
        };
        Some(p)
    } else {
        None
    };

    let (ok, reason) = community_authz::decide_move_target(&session.user, &row, parent_row.as_ref());
    if !ok {
        return json_err(StatusCode::FORBIDDEN, reason);
    }

    let (sub_height, sub_ids) = match community_move_shape(pool, row.id).await {
        Ok(s) => s,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };
    if let Some(par) = parent_row.as_ref() {
        if sub_ids.contains(&par.id) {
            return bad_req("자기 자신 또는 하위 페이지 아래로 옮길 수 없습니다");
        }
        let parent_depth = community_page_depth(pool, Some(par.id)).await.unwrap_or(0);
        if parent_depth + sub_height > 8 {
            return bad_req("페이지 깊이 한도(8단계)를 넘어 옮길 수 없습니다");
        }
    }

    let mut tx = match pool.begin().await {
        Ok(t) => t,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let new_parent_id = parent_row.as_ref().map(|p| p.id);
    let new_pos = match body.position {
        Some(pos) if pos >= 0 => pos,
        _ => match community_next_position(&mut *tx, row.space_id, new_parent_id).await {
            Ok(p) => p,
            Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
        },
    };

    if sqlx::query(
        "UPDATE community.pages \
            SET parent_page_id = $1, position = $2, updated_at = now() \
          WHERE id = $3 AND deleted_at IS NULL",
    )
    .bind(new_parent_id)
    .bind(new_pos)
    .bind(row.id)
    .execute(&mut *tx)
    .await
    .is_err()
    {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    if crate::db_props::community_db_sync_row(&mut tx, row.id, session.user.id)
        .await
        .is_err()
    {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    if tx.commit().await.is_err() {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    audit_community(
        &state,
        &ctx,
        Some(&session.user),
        "page.move",
        Some("page"),
        Some(row.id),
        Some(&row.title),
        "allow",
        None,
        Some(&json!({ "public_id": public_id.to_string(), "parent_id": body.parent_id, "position": new_pos })),
        "페이지 이동",
    )
    .await;

    (StatusCode::OK, Json(json!({ "ok": true, "position": new_pos }))).into_response()
}

// ─────────────────────────────────────────────────────────────────────────────
// 9. pages_visibility (PATCH /api/pages/{id}/visibility)
// ─────────────────────────────────────────────────────────────────────────────

#[derive(Debug, Deserialize)]
pub struct PageVisibilityBody {
    pub visibility: String,
    pub cascade: Option<bool>,
}

/// Changes a personal page's visibility (`PATCH /api/pages/{id}/visibility`), enforcing
/// parent/descendant invariants, file-level bounds, and sensitive attachment guards.
pub async fn pages_visibility(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(id_str): AxumPath<String>,
    Json(body): Json<PageVisibilityBody>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.write",
        "PATCH /api/pages/{id}/visibility",
        false,
        true,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let Some(public_id) = parse_uuid_str(&id_str) else {
        return json_err(StatusCode::NOT_FOUND, "페이지를 찾을 수 없습니다");
    };
    let pool = state.db.pool();
    let row = match community_page_row(pool, public_id, &session.user).await {
        Ok(Some(r)) => r,
        Ok(None) => return json_err(StatusCode::NOT_FOUND, "페이지를 찾을 수 없습니다"),
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let (ok, reason) =
        community_authz::decide_visibility_change(&session.user, &row, &body.visibility);
    if !ok {
        return json_err(StatusCode::FORBIDDEN, reason);
    }

    if let Some(pid) = row.parent_page_id {
        if let Ok(Some(par)) =
            crate::shared_sql::community_page_row_by_id(pool, pid, &session.user, false, false, false).await
        {
            let pvis = community_authz::base_visibility(&par).unwrap_or("private");
            if !community_authz::fits_under_parent(&body.visibility, pvis) {
                return bad_req("상위 페이지보다 넓게 공개할 수 없습니다");
            }
        }
    }

    let cascade = body.cascade.unwrap_or(false);
    if !cascade {
        let wider = community_descendants_wider(pool, row.id, &body.visibility)
            .await
            .unwrap_or(0);
        if wider > 0 {
            return (
                StatusCode::CONFLICT,
                Json(json!({
                    "error": "wider_descendants",
                    "message": "하위 페이지 중 더 넓은 공개 범위가 있어 함께 바꿀지 확인이 필요합니다.",
                    "count": wider,
                })),
            )
                .into_response();
        }
    } else {
        let differ = community_descendants_differ(pool, row.id, &body.visibility)
            .await
            .unwrap_or(0);
        if differ > 0 {
            // Proceeding with cascade update below
        }
    }

    let empty = doc::empty_doc();
    let extracted = doc::extract_doc(row.doc.as_ref().unwrap_or(&empty));
    if !extracted.tbox_file_refs.is_empty() {
        let (fok, bad_files) = community_file_refs_ok(
            pool,
            &extracted.tbox_file_refs,
            &body.visibility,
            row.owner_team_id,
            None,
        )
        .await
        .unwrap_or((false, Vec::new()));
        if !fok {
            let ids: Vec<String> = bad_files.into_iter().map(|u| u.to_string()).collect();
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({
                    "error": "file_too_narrow",
                    "message": "본문에 든 파일 등급이 새 공개 범위보다 좁습니다.",
                    "file_ids": ids,
                })),
            )
                .into_response();
        }
    }

    if community_attachment_wide(pool, row.id, &body.visibility)
        .await
        .unwrap_or(false)
    {
        return bad_req("민감정보가 포함된 첨부 파일이 있어 공개 범위를 넓힐 수 없습니다");
    }

    let mut tx = match pool.begin().await {
        Ok(t) => t,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    if cascade {
        if sqlx::query(
            r#"
            WITH RECURSIVE sub AS (
                SELECT id FROM community.pages WHERE id = $1 AND deleted_at IS NULL
                UNION ALL
                SELECT p.id FROM sub JOIN community.pages p ON p.parent_page_id = sub.id WHERE p.deleted_at IS NULL
            )
            UPDATE community.pages p
               SET visibility = $2, updated_at = now()
              FROM sub
             WHERE p.id = sub.id AND p.visibility <> 'published'
            "#,
        )
        .bind(row.id)
        .bind(&body.visibility)
        .execute(&mut *tx)
        .await
        .is_err()
        {
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
        }
    } else if sqlx::query(
        "UPDATE community.pages SET visibility = $1, updated_at = now() \
         WHERE id = $2 AND deleted_at IS NULL",
    )
    .bind(&body.visibility)
    .bind(row.id)
    .execute(&mut *tx)
    .await
    .is_err()
    {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    if tx.commit().await.is_err() {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    audit_community(
        &state,
        &ctx,
        Some(&session.user),
        "page.visibility",
        Some("page"),
        Some(row.id),
        Some(&row.title),
        "allow",
        None,
        Some(&json!({ "visibility": body.visibility, "cascade": cascade })),
        "공개 범위 변경",
    )
    .await;

    (
        StatusCode::OK,
        Json(json!({ "ok": true, "visibility": body.visibility })),
    )
        .into_response()
}

// ─────────────────────────────────────────────────────────────────────────────
// 10. pages_delete (DELETE /api/pages/{id})
// ─────────────────────────────────────────────────────────────────────────────

/// Soft-deletes a page and its descendants into the 30-day trash (`DELETE /api/pages/{id}`).
pub async fn pages_delete(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(id_str): AxumPath<String>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.write",
        "DELETE /api/pages/{id}",
        false,
        true,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let Some(public_id) = parse_uuid_str(&id_str) else {
        return json_err(StatusCode::NOT_FOUND, "페이지를 찾을 수 없습니다");
    };
    let pool = state.db.pool();
    let row = match community_page_row_nodoc(pool, public_id, &session.user).await {
        Ok(Some(r)) => r,
        Ok(None) => return json_err(StatusCode::NOT_FOUND, "페이지를 찾을 수 없습니다"),
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let (ok, reason) = community_authz::decide_page_manage(&session.user, &row);
    if !ok {
        return json_err(StatusCode::FORBIDDEN, reason);
    }

    let (_, sub_ids) = match community_move_shape(pool, row.id).await {
        Ok(s) => s,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let mut tx = match pool.begin().await {
        Ok(t) => t,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    if sqlx::query(
        "UPDATE community.pages \
            SET deleted_at = now(), deleted_by = $1, purge_after = now() + interval '30 days' \
          WHERE id = ANY($2) AND deleted_at IS NULL",
    )
    .bind(session.user.id)
    .bind(&sub_ids)
    .execute(&mut *tx)
    .await
    .is_err()
    {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    let _ = sqlx::query("DELETE FROM community.my_tasks_projects WHERE page_id = ANY($1)")
        .bind(&sub_ids)
        .execute(&mut *tx)
        .await;

    if tx.commit().await.is_err() {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    audit_community(
        &state,
        &ctx,
        Some(&session.user),
        "page.delete",
        Some("page"),
        Some(row.id),
        Some(&row.title),
        "allow",
        None,
        Some(&json!({ "public_id": public_id.to_string(), "count": sub_ids.len() })),
        "페이지 휴지통 이동",
    )
    .await;

    (
        StatusCode::OK,
        Json(json!({ "ok": true, "deleted_count": sub_ids.len() })),
    )
        .into_response()
}

// ─────────────────────────────────────────────────────────────────────────────
// 11. pages_heartbeat (POST /api/pages/{id}/heartbeat)
// ─────────────────────────────────────────────────────────────────────────────

/// Upserts the caller's edit-session heartbeat and returns active co-editors (`POST /api/pages/{id}/heartbeat`).
pub async fn pages_heartbeat(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(id_str): AxumPath<String>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.write",
        "POST /api/pages/{id}/heartbeat",
        false,
        true,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let Some(public_id) = parse_uuid_str(&id_str) else {
        return json_err(StatusCode::NOT_FOUND, "페이지를 찾을 수 없습니다");
    };
    let pool = state.db.pool();
    let row = match community_page_row_nodoc(pool, public_id, &session.user).await {
        Ok(Some(r)) => r,
        Ok(None) => return json_err(StatusCode::NOT_FOUND, "페이지를 찾을 수 없습니다"),
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let (ok, reason) = community_authz::decide_page_change(&session.user, &row);
    if !ok {
        return json_err(StatusCode::FORBIDDEN, reason);
    }

    if sqlx::query(
        "INSERT INTO community.page_edit_sessions (page_id, user_id, last_seen_at) \
         VALUES ($1, $2, now()) \
         ON CONFLICT (page_id, user_id) DO UPDATE SET last_seen_at = now()",
    )
    .bind(row.id)
    .bind(session.user.id)
    .execute(pool)
    .await
    .is_err()
    {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    #[derive(Serialize, sqlx::FromRow)]
    struct EditorRow {
        user_id: i64,
        username: String,
        display_name: Option<String>,
        last_seen_at: DateTime<Utc>,
    }
    let editors = sqlx::query_as::<_, EditorRow>(
        "SELECT es.user_id, u.username, u.display_name, es.last_seen_at \
         FROM community.page_edit_sessions es \
         JOIN public.users u ON u.id = es.user_id \
         WHERE es.page_id = $1 AND es.user_id <> $2 \
           AND es.last_seen_at > now() - interval '45 seconds' \
           AND u.is_active = true \
         ORDER BY es.last_seen_at DESC",
    )
    .bind(row.id)
    .bind(session.user.id)
    .fetch_all(pool)
    .await
    .unwrap_or_default();

    (StatusCode::OK, Json(json!({ "editors": editors }))).into_response()
}

// ─────────────────────────────────────────────────────────────────────────────
// 12. pages_export (GET /api/pages/{id}/export)
// ─────────────────────────────────────────────────────────────────────────────

#[derive(Debug, Deserialize)]
pub struct ExportQuery {
    pub format: Option<String>,
    pub tree: Option<String>,
    pub include_children: Option<String>,
}

/// Exports a page (or subtree up to 200 pages / 20 MiB ZIP) as Markdown or HTML (`GET /api/pages/{id}/export`).
pub async fn pages_export(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(id_str): AxumPath<String>,
    Query(query): Query<ExportQuery>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.write",
        "GET /api/pages/{id}/export",
        false,
        false,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let Some(public_id) = parse_uuid_str(&id_str) else {
        return json_err(StatusCode::NOT_FOUND, "페이지를 찾을 수 없습니다");
    };
    let fmt = query.format.as_deref().unwrap_or("md");
    if !matches!(fmt, "md" | "html") {
        return bad_req("format 은 md 또는 html 이어야 합니다");
    }
    let include_children =
        query.tree.as_deref() == Some("1") || query.include_children.as_deref() == Some("1");
    let pool = state.db.pool();

    let mut root = match community_page_row(pool, public_id, &session.user).await {
        Ok(Some(r)) => r,
        Ok(None) => return json_err(StatusCode::NOT_FOUND, "페이지를 찾을 수 없습니다"),
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let (ok, reason) = community_authz::decide_page_export(&session.user, &root);
    if !ok {
        audit_community(
            &state,
            &ctx,
            Some(&session.user),
            "page.export",
            Some("page"),
            Some(root.id),
            Some(&root.title),
            "deny",
            Some(reason),
            Some(&json!({ "public_id": public_id.to_string(), "format": fmt })),
            "내보내기 거부",
        )
        .await;
        return json_err(StatusCode::NOT_FOUND, "페이지를 찾을 수 없습니다");
    }

    let perms = match load_user_permissions(pool, &session.user.role).await {
        Ok(p) => p,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    if !include_children {
        if community_page_is_anon(&root) {
            community_mask_anon_page(&mut root, &session.user);
        }
        let render_ctx = match build_doc_render_ctx(&state, &root, &session.user, &perms, false).await {
            Ok(c) => c,
            Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
        };
        let empty = doc::empty_doc();
        let doc_val = root.doc.as_ref().unwrap_or(&empty);
        let (bytes, ctype, ext) = if fmt == "html" {
            let body = render_doc_html(doc_val, &render_ctx);
            let html = format!(
                "<!doctype html><html lang=\"ko\"><head><meta charset=\"utf-8\"><title>{}</title></head><body><h1>{}</h1>{body}</body></html>",
                moa_web::html::escape_html(&root.title),
                moa_web::html::escape_html(&root.title),
            );
            (html.into_bytes(), "text/html; charset=utf-8", "html")
        } else {
            let md = render_doc_markdown(&root.title, doc_val, &render_ctx);
            (md.into_bytes(), "text/markdown; charset=utf-8", "md")
        };

        if bytes.len() > MAX_EXPORT_BYTES {
            return json_err(
                StatusCode::PAYLOAD_TOO_LARGE,
                "내보내기 크기 제한(20MB)을 넘었습니다",
            );
        }

        audit_community(
            &state,
            &ctx,
            Some(&session.user),
            "page.export",
            Some("page"),
            Some(root.id),
            Some(&root.title),
            "allow",
            None,
            Some(&json!({ "public_id": public_id.to_string(), "format": fmt, "granted_by": reason })),
            "페이지 내보내기",
        )
        .await;

        let disp = format!("attachment; filename=\"page-{}.{ext}\"", root.public_id);
        return build_download_response(bytes, ctype, &disp);
    }

    // Subtree ZIP export (max 200 documents, 20 MiB total)
    let sub_public_ids: Vec<Uuid> = match sqlx::query_scalar(
        r#"
        WITH RECURSIVE sub AS (
            SELECT id, public_id, 1 AS d FROM community.pages WHERE id = $1 AND deleted_at IS NULL
            UNION ALL
            SELECT p.id, p.public_id, sub.d + 1
              FROM sub JOIN community.pages p ON p.parent_page_id = sub.id
             WHERE p.deleted_at IS NULL AND p.database_id IS NULL AND sub.d < 16
        )
        SELECT public_id FROM sub LIMIT 201
        "#,
    )
    .bind(root.id)
    .fetch_all(pool)
    .await
    {
        Ok(v) => v,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    if sub_public_ids.len() > 200 {
        return bad_req("한 번에 최대 200개 문서까지만 내보낼 수 있습니다");
    }

    let mut buf = Cursor::new(Vec::new());
    let mut exported_count = 0usize;
    let mut total_raw_bytes = 0usize;
    {
        let mut zip = ZipWriter::new(&mut buf);
        let opts = SimpleFileOptions::default();
        let mut used_names = HashSet::new();
        for pid in sub_public_ids {
            let Ok(Some(mut r)) = community_page_row(pool, pid, &session.user).await else {
                continue;
            };
            if !community_authz::decide_page_export(&session.user, &r).0 {
                continue;
            }
            if community_page_is_anon(&r) {
                community_mask_anon_page(&mut r, &session.user);
            }
            let Ok(rctx) = build_doc_render_ctx(&state, &r, &session.user, &perms, false).await else {
                continue;
            };
            let empty = doc::empty_doc();
            let dv = r.doc.as_ref().unwrap_or(&empty);
            let (content, ext) = if fmt == "html" {
                let body = render_doc_html(dv, &rctx);
                (
                    format!(
                        "<!doctype html><html lang=\"ko\"><head><meta charset=\"utf-8\"><title>{}</title></head><body><h1>{}</h1>{body}</body></html>",
                        moa_web::html::escape_html(&r.title),
                        moa_web::html::escape_html(&r.title),
                    )
                    .into_bytes(),
                    "html",
                )
            } else {
                (render_doc_markdown(&r.title, dv, &rctx).into_bytes(), "md")
            };
            total_raw_bytes += content.len();
            if total_raw_bytes > MAX_EXPORT_BYTES {
                return json_err(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    "내보내기 크기 제한(20MB)을 넘었습니다",
                );
            }
            let safe_base: String = r
                .title
                .chars()
                .map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
                .take(48)
                .collect();
            let mut fname = format!("{safe_base}_{}.{ext}", &r.public_id.to_string()[..8]);
            while !used_names.insert(fname.clone()) {
                fname = format!("{safe_base}_{}.{ext}", r.public_id);
            }
            if zip.start_file(fname, opts).is_err() || zip.write_all(&content).is_err() {
                return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
            }
            exported_count += 1;
        }
        if zip.finish().is_err() {
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
        }
    }

    let zip_bytes = buf.into_inner();
    if zip_bytes.len() > MAX_EXPORT_BYTES {
        return json_err(
            StatusCode::PAYLOAD_TOO_LARGE,
            "내보내기 크기 제한(20MB)을 넘었습니다",
        );
    }

    audit_community(
        &state,
        &ctx,
        Some(&session.user),
        "page.export",
        Some("page"),
        Some(root.id),
        Some(&root.title),
        "allow",
        None,
        Some(&json!({ "public_id": public_id.to_string(), "format": fmt, "count": exported_count })),
        "페이지 묶음 내보내기",
    )
    .await;

    let disp = format!("attachment; filename=\"export-{}.zip\"", root.public_id);
    build_download_response(zip_bytes, "application/zip", &disp)
}

fn build_download_response(bytes: Vec<u8>, ctype: &str, disp: &str) -> Response {
    let mut resp = (StatusCode::OK, bytes).into_response();
    let h = resp.headers_mut();
    if let Ok(v) = HeaderValue::from_str(ctype) {
        h.insert(CONTENT_TYPE, v);
    }
    if let Ok(v) = HeaderValue::from_str(disp) {
        h.insert(CONTENT_DISPOSITION, v);
    }
    h.insert(X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    h.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp
}

// ─────────────────────────────────────────────────────────────────────────────
// 13. pages_properties (PATCH /api/pages/{id}/properties)
// ─────────────────────────────────────────────────────────────────────────────

#[derive(Debug, Deserialize)]
pub struct PagePropertiesBody {
    pub status: Option<Value>,
    pub due_date: Option<Value>,
    pub start_date: Option<Value>,
    pub assignee_id: Option<Value>,
    pub page_kind: Option<String>,
    pub resolved: Option<bool>,
}

/// Updates fixed page properties (`status`, `due_date`, `start_date`, `assignee_id`, `page_kind`, `resolved`)
/// and records immutable `community.page_property_events` rows (`PATCH /api/pages/{id}/properties`).
pub async fn pages_properties(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(id_str): AxumPath<String>,
    Json(body): Json<PagePropertiesBody>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.write",
        "PATCH /api/pages/{id}/properties",
        false,
        true,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let Some(public_id) = parse_uuid_str(&id_str) else {
        return json_err(StatusCode::NOT_FOUND, "페이지를 찾을 수 없습니다");
    };
    let pool = state.db.pool();
    let row = match community_page_row_nodoc(pool, public_id, &session.user).await {
        Ok(Some(r)) => r,
        Ok(None) => return json_err(StatusCode::NOT_FOUND, "페이지를 찾을 수 없습니다"),
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let (can_change, reason) = community_authz::decide_page_change(&session.user, &row);
    if !can_change {
        return json_err(StatusCode::FORBIDDEN, reason);
    }

    let next_status: Option<Option<String>> = match body.status {
        None => None,
        Some(Value::Null) => Some(None),
        Some(Value::String(ref s)) if s.trim().is_empty() => Some(None),
        Some(Value::String(ref s)) if doc::is_valid_status(s.trim()) => {
            Some(Some(s.trim().to_string()))
        }
        _ => return bad_req("status 값이 올바르지 않습니다"),
    };

    let next_due: Option<Option<NaiveDate>> = match body.due_date {
        None => None,
        Some(Value::Null) => Some(None),
        Some(Value::String(ref s)) if s.trim().is_empty() => Some(None),
        Some(Value::String(ref s)) => match NaiveDate::parse_from_str(s.trim(), "%Y-%m-%d") {
            Ok(d) => Some(Some(d)),
            Err(_) => return bad_req("due_date 형식이 올바르지 않습니다(YYYY-MM-DD)"),
        },
        _ => return bad_req("due_date 형식이 올바르지 않습니다"),
    };

    let next_start: Option<Option<NaiveDate>> = match body.start_date {
        None => None,
        Some(Value::Null) => Some(None),
        Some(Value::String(ref s)) if s.trim().is_empty() => Some(None),
        Some(Value::String(ref s)) => match NaiveDate::parse_from_str(s.trim(), "%Y-%m-%d") {
            Ok(d) => Some(Some(d)),
            Err(_) => return bad_req("start_date 형식이 올바르지 않습니다(YYYY-MM-DD)"),
        },
        _ => return bad_req("start_date 형식이 올바르지 않습니다"),
    };

    let next_assignee: Option<Option<(i64, String)>> = match body.assignee_id {
        None => None,
        Some(Value::Null) => Some(None),
        Some(Value::Number(ref n)) => {
            let Some(uid) = n.as_i64().filter(|v| *v > 0) else {
                return bad_req("assignee_id 값이 올바르지 않습니다");
            };
            let target = match sqlx::query_as::<_, UserRow>(
                "SELECT id, username, password_hash, role, team_id, is_active, failed_count, \
                        locked_until, created_at, expires_at, mfa_secret, mfa_enabled, mfa_last_step, \
                        updated_at, must_change_password, mfa_setup_required, mfa_recovery_required, \
                        password_changed_at, temp_password_issued_at, display_name, high_contrast, invited_account \
                 FROM public.users WHERE id = $1 AND is_active = true",
            )
            .bind(uid)
            .fetch_optional(pool)
            .await
            {
                Ok(Some(u)) => u,
                Ok(None) => return bad_req("지정할 수 없는 담당자입니다"),
                Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
            };
            let target_row = match community_page_row_nodoc(pool, public_id, &target).await {
                Ok(Some(tr)) => tr,
                _ => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
            };
            if !community_authz::decide_page_change(&target, &target_row).0 {
                return bad_req("이 페이지를 편집할 수 있는 사용자만 담당자로 지정할 수 있습니다");
            }
            Some(Some((target.id, target.username)))
        }
        _ => return bad_req("assignee_id 형식이 올바르지 않습니다"),
    };

    if let Some(ref pk) = body.page_kind {
        if !matches!(pk.as_str(), "page" | "procedure" | "dashboard") {
            return bad_req("page_kind 값이 올바르지 않습니다");
        }
    }

    let mut tx = match pool.begin().await {
        Ok(t) => t,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    if let Some(ref st_opt) = next_status {
        if *st_opt != row.status {
            if sqlx::query("UPDATE community.pages SET status = $1, updated_at = now() WHERE id = $2")
                .bind(st_opt)
                .bind(row.id)
                .execute(&mut *tx)
                .await
                .is_err()
            {
                return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
            }
            let _ = crate::shared_sql::community_insert_property_event(
                &mut *tx,
                row.id,
                "status",
                row.status.as_deref(),
                st_opt.as_deref(),
                session.user.id,
            )
            .await;
        }
    }

    if let Some(ref d_opt) = next_due {
        if *d_opt != row.due_date {
            if sqlx::query("UPDATE community.pages SET due_date = $1, updated_at = now() WHERE id = $2")
                .bind(*d_opt)
                .bind(row.id)
                .execute(&mut *tx)
                .await
                .is_err()
            {
                return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
            }
            let from_s = row.due_date.map(|d| d.to_string());
            let to_s = d_opt.map(|d| d.to_string());
            let _ = crate::shared_sql::community_insert_property_event(
                &mut *tx,
                row.id,
                "due",
                from_s.as_deref(),
                to_s.as_deref(),
                session.user.id,
            )
            .await;
        }
    }

    if let Some(ref s_opt) = next_start {
        if *s_opt != row.start_date {
            if sqlx::query("UPDATE community.pages SET start_date = $1, updated_at = now() WHERE id = $2")
                .bind(*s_opt)
                .bind(row.id)
                .execute(&mut *tx)
                .await
                .is_err()
            {
                return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
            }
            let from_s = row.start_date.map(|d| d.to_string());
            let to_s = s_opt.map(|d| d.to_string());
            let _ = crate::shared_sql::community_insert_property_event(
                &mut *tx,
                row.id,
                "start",
                from_s.as_deref(),
                to_s.as_deref(),
                session.user.id,
            )
            .await;
        }
    }

    if let Some(ref a_opt) = next_assignee {
        let new_aid = a_opt.as_ref().map(|(id, _)| *id);
        if new_aid != row.assignee_id {
            if sqlx::query("UPDATE community.pages SET assignee_id = $1, updated_at = now() WHERE id = $2")
                .bind(new_aid)
                .bind(row.id)
                .execute(&mut *tx)
                .await
                .is_err()
            {
                return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
            }
            let _ = crate::shared_sql::community_insert_property_event(
                &mut *tx,
                row.id,
                "assignee",
                row.assignee_username.as_deref(),
                a_opt.as_ref().map(|(_, u)| u.as_str()),
                session.user.id,
            )
            .await;
        }
    }

    if let Some(ref pk) = body.page_kind {
        if pk != &row.page_kind {
            if sqlx::query("UPDATE community.pages SET page_kind = $1, updated_at = now() WHERE id = $2")
                .bind(pk)
                .bind(row.id)
                .execute(&mut *tx)
                .await
                .is_err()
            {
                return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
            }
            let _ = crate::shared_sql::community_insert_property_event(
                &mut *tx,
                row.id,
                "kind",
                Some(row.page_kind.as_str()),
                Some(pk.as_str()),
                session.user.id,
            )
            .await;
        }
    }

    if let Some(res_flag) = body.resolved {
        if res_flag != row.resolved {
            if sqlx::query("UPDATE community.pages SET resolved = $1, updated_at = now() WHERE id = $2")
                .bind(res_flag)
                .bind(row.id)
                .execute(&mut *tx)
                .await
                .is_err()
            {
                return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
            }
            let _ = crate::shared_sql::community_insert_property_event(
                &mut *tx,
                row.id,
                "resolved",
                Some(if row.resolved { "true" } else { "false" }),
                Some(if res_flag { "true" } else { "false" }),
                session.user.id,
            )
            .await;
        }
    }

    if tx.commit().await.is_err() {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    audit_community(
        &state,
        &ctx,
        Some(&session.user),
        "page.properties",
        Some("page"),
        Some(row.id),
        Some(&row.title),
        "allow",
        None,
        Some(&json!({ "public_id": public_id.to_string() })),
        "페이지 속성 변경",
    )
    .await;

    let updated = match community_page_row_nodoc(pool, public_id, &session.user).await {
        Ok(Some(r)) => r,
        _ => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };
    (StatusCode::OK, Json(json!({ "page": page_summary_json(&updated, &session.user) }))).into_response()
}

// ─────────────────────────────────────────────────────────────────────────────
// 14. assignee_candidates (GET /api/pages/{id}/assignee-candidates)
// ─────────────────────────────────────────────────────────────────────────────

#[derive(Debug, Deserialize)]
pub struct CandidatesQuery {
    pub q: Option<String>,
}

/// Lists active users eligible to edit `page` as assignee candidates (`GET /api/pages/{id}/assignee-candidates`).
pub async fn assignee_candidates(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(id_str): AxumPath<String>,
    Query(query): Query<CandidatesQuery>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.read",
        "GET /api/pages/{id}/assignee-candidates",
        false,
        false,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let Some(public_id) = parse_uuid_str(&id_str) else {
        return json_err(StatusCode::NOT_FOUND, "페이지를 찾을 수 없습니다");
    };
    let pool = state.db.pool();
    let row = match community_page_row_nodoc(pool, public_id, &session.user).await {
        Ok(Some(r)) => r,
        Ok(None) => return json_err(StatusCode::NOT_FOUND, "페이지를 찾을 수 없습니다"),
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    if !community_authz::decide_page_read(&session.user, &row).0
        || !community_authz::decide_page_change(&session.user, &row).0
    {
        return json_err(StatusCode::FORBIDDEN, "권한이 없습니다");
    }

    let mut qb: QueryBuilder<'_, Postgres> = QueryBuilder::new(
        "SELECT u.id, u.username, u.display_name, u.role, u.team_id \
         FROM public.users u \
         WHERE u.is_active = true AND u.role <> ",
    );
    qb.push_bind(ROLE_GUEST);
    qb.push(" AND (");

    match row.space_kind.as_str() {
        "personal" => {
            qb.push("u.id = ");
            qb.push_bind(row.space_owner_user_id.unwrap_or(0));
            qb.push(
                " OR EXISTS(SELECT 1 FROM community.page_shares ps \
                             LEFT JOIN community.share_group_members gm ON gm.group_id = ps.group_id \
                             WHERE ps.page_id = ",
            );
            qb.push_bind(row.id);
            qb.push(" AND ps.level = 'edit' AND (ps.user_id = u.id OR gm.user_id = u.id))");
        }
        "team" => {
            qb.push("u.team_id = ");
            qb.push_bind(row.space_team_id.unwrap_or(-1));
            qb.push(
                " OR EXISTS(SELECT 1 FROM community.page_shares ps \
                             LEFT JOIN community.share_group_members gm ON gm.group_id = ps.group_id \
                             WHERE ps.page_id = ",
            );
            qb.push_bind(row.id);
            qb.push(" AND ps.level = 'edit' AND (ps.user_id = u.id OR gm.user_id = u.id))");
        }
        _ => {
            qb.push("u.id = ");
            qb.push_bind(row.author_id.unwrap_or(0));
        }
    }
    qb.push(")");

    if let Some(q) = query.q.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let like = like_pattern(q);
        qb.push(" AND (u.username ILIKE ");
        qb.push_bind(like.clone());
        qb.push(" ESCAPE '#' OR COALESCE(u.display_name, '') ILIKE ");
        qb.push_bind(like);
        qb.push(" ESCAPE '#')");
    }

    qb.push(" ORDER BY COALESCE(u.display_name, u.username) ASC LIMIT 30");

    match qb
        .build_query_as::<AssigneeCandidateRow>()
        .fetch_all(pool)
        .await
    {
        Ok(candidates) => (StatusCode::OK, Json(json!({ "candidates": candidates }))).into_response(),
        Err(e) => {
            tracing::error!("space_me failed: {e}");
            json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류")
        }
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// 15. my_tasks (GET /api/my-tasks)
// ─────────────────────────────────────────────────────────────────────────────

#[derive(Debug, Deserialize)]
pub struct MyTasksQuery {
    pub show_done: Option<String>,
}

/// Lists the caller's tasks bucketed by Seoul due date (`overdue`, `today`, `week`, `later`, `no_date`).
pub async fn my_tasks(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Query(query): Query<MyTasksQuery>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.read",
        "GET /api/my-tasks",
        false,
        false,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let show_done = query.show_done.as_deref() == Some("1");
    let pool = state.db.pool();
    let perms = match load_user_permissions(pool, &session.user.role).await {
        Ok(p) => p,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let mut qb: QueryBuilder<'_, Postgres> = QueryBuilder::new(
        "SELECT p.id, p.public_id, p.space_id, p.parent_page_id, p.position, \
                p.title, p.icon, p.font, p.small_text, p.full_width, p.visibility, \
                NULL::jsonb AS doc, p.doc_version, p.plain_text, p.block_count, \
                p.author_id, p.last_edited_by, p.created_at, p.updated_at, \
                p.deleted_at, p.deleted_by, p.purge_after, p.view_count, \
                p.status, p.assignee_id, p.due_date, p.start_date, \
                p.database_id, p.properties, p.purged_at, \
                p.published_board_id, p.published_from, p.published_at, p.published_by, \
                p.hidden_at, p.hidden_by, p.resolved, \
                p.verified_by, p.verified_at, p.verify_expires_at, p.page_kind, \
                p.form_view_id, p.form_anonymous, p.public_form_response, \
                p.external_key, p.external_missing, p.external_connector_id, \
                aip.version AS ai_allowed_version, \
                s.kind AS space_kind, s.owner_user_id AS space_owner_user_id, s.team_id AS space_team_id, \
                s.name AS space_name, s.access_level AS space_access_level, s.notice AS space_notice, \
                s.board_kind AS space_board_kind, s.area AS space_area, s.is_active AS space_is_active, \
                s.web_publish_allowed AS web_publish_allowed, \
                owner.team_id AS owner_team_id, owner.username AS owner_username, owner.display_name AS owner_display_name, \
                author.username AS author_username, author.display_name AS author_display_name, author.team_id AS author_team_id, \
                editor.username AS editor_username, editor.display_name AS editor_display_name, \
                assignee.username AS assignee_username, assignee.display_name AS assignee_display_name, \
                verifier.username AS verifier_username, verifier.display_name AS verifier_display_name, \
                CASE WHEN p.verified_at IS NULL THEN 'none' WHEN p.verify_expires_at IS NOT NULL AND p.verify_expires_at <= now() THEN 'expired' ELSE 'verified' END AS verify_state, \
                pb.kind AS pub_kind, pb.access_level AS pub_access_level, pb.team_id AS pub_team_id, \
                pb.name AS pub_name, pb.is_active AS pub_is_active, pb.board_kind AS pub_board_kind, pb.area AS pub_area, \
                dbself.id AS db_self_id, dbself.public_id AS db_self_public_id, \
                dbself.schema AS db_self_schema, dbself.views AS db_self_views, \
                dbself.purpose AS db_self_purpose, dbself.color AS db_self_color, \
                dbrow.public_id AS db_row_public_id, dbpage.public_id AS db_row_page_public_id, \
                dbpage.title AS db_row_title, dbrow.schema AS db_row_schema, dbrow.purpose AS db_row_purpose, \
                COALESCE(sr.share_rank, 0)::int AS share_rank, \
                sr.share_level AS share_level, sr.share_user_id AS share_user_id, \
                COALESCE(sr.form_direct_share, false) AS form_direct_share, \
                (pf.page_id IS NOT NULL) AS is_favorite \
         FROM community.pages p \
         JOIN community.spaces s ON s.id = p.space_id \
         LEFT JOIN public.users owner ON owner.id = s.owner_user_id \
         LEFT JOIN public.users author ON author.id = p.author_id \
         LEFT JOIN public.users editor ON editor.id = p.last_edited_by \
         LEFT JOIN public.users assignee ON assignee.id = p.assignee_id \
         LEFT JOIN public.users verifier ON verifier.id = p.verified_by \
         LEFT JOIN community.spaces pb ON pb.id = p.published_board_id \
         LEFT JOIN community.databases dbself ON dbself.page_id = p.id \
         LEFT JOIN community.databases dbrow ON dbrow.id = p.database_id \
         LEFT JOIN community.pages dbpage ON dbpage.id = dbrow.page_id \
         LEFT JOIN community.ai_page_permissions aip ON aip.page_id = p.id \
         LEFT JOIN community.page_favorites pf ON pf.page_id = p.id AND pf.user_id = ",
    );
    qb.push_bind(effective_share_viewer_id(&session.user));
    push_share_rank_join(&mut qb, effective_share_viewer_id(&session.user));
    qb.push(" WHERE p.deleted_at IS NULL AND (");
    qb.push("p.assignee_id = ");
    qb.push_bind(session.user.id);
    qb.push(" OR (p.assignee_id IS NULL AND (s.owner_user_id = ");
    qb.push_bind(session.user.id);
    qb.push(" OR p.author_id = ");
    qb.push_bind(session.user.id);
    qb.push(") AND (p.status IS NOT NULL OR p.due_date IS NOT NULL OR p.start_date IS NOT NULL OR dbrow.purpose IN ('project','my_tasks'))))");
    if !show_done {
        qb.push(" AND COALESCE(p.status, 'todo') <> 'done'");
    }
    qb.push(" AND ");
    community_visible_pages_where(&mut qb, &session.user, &perms);
    qb.push(" ORDER BY p.due_date ASC NULLS LAST, p.updated_at DESC LIMIT 200");

    let rows = match qb.build_query_as::<PageRow>().fetch_all(pool).await {
        Ok(r) => r,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    // Seoul (+09:00) today date
    let seoul_today = (Utc::now() + Duration::hours(9)).date_naive();
    let days_until_sunday = (7 - seoul_today.weekday().number_from_monday() as i64).max(0);
    let week_end = seoul_today + Duration::days(days_until_sunday);

    let mut buckets: HashMap<&'static str, Vec<Value>> = HashMap::from([
        ("overdue", Vec::new()),
        ("today", Vec::new()),
        ("week", Vec::new()),
        ("later", Vec::new()),
        ("no_date", Vec::new()),
    ]);

    for r in rows {
        let bucket = match r.due_date {
            None => "no_date",
            Some(d) if d < seoul_today => "overdue",
            Some(d) if d == seoul_today => "today",
            Some(d) if d <= week_end => "week",
            Some(_) => "later",
        };
        let item = json!({
            "id": r.public_id,
            "title": r.title,
            "status": r.status,
            "due_date": r.due_date,
            "start_date": r.start_date,
            "space_id": r.space_id,
            "space_name": r.space_name,
            "project_id": r.db_row_page_public_id,
            "project_title": r.db_row_title,
            "project_purpose": r.db_row_purpose,
            "can_edit": community_authz::decide_page_change(&session.user, &r).0,
            "updated_at": r.updated_at,
        });
        buckets.get_mut(bucket).unwrap().push(item);
    }

    (
        StatusCode::OK,
        Json(json!({
            "today": seoul_today,
            "buckets": {
                "overdue": buckets["overdue"],
                "today": buckets["today"],
                "week": buckets["week"],
                "later": buckets["later"],
                "no_date": buckets["no_date"],
            }
        })),
    )
        .into_response()
}

// ─────────────────────────────────────────────────────────────────────────────
// 16. usage_guide_api (GET/PUT/POST /api/usage-guide)
// ─────────────────────────────────────────────────────────────────────────────

#[derive(Debug, Deserialize)]
pub struct UsageGuideUpdateBody {
    pub status: String,
    pub context: String,
    pub step: i16,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
struct UsageGuideRow {
    version: i32,
    status: String,
    context: String,
    step: i16,
    updated_at: DateTime<Utc>,
}

/// Reads or updates the user's product tour progress in `community.usage_guides` (`GET`/`PUT`/`POST /api/usage-guide`).
pub async fn usage_guide_api(
    method: Method,
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    body: Option<Json<UsageGuideUpdateBody>>,
) -> Response {
    let is_write = matches!(method, Method::PUT | Method::POST);
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.read",
        if is_write {
            "PUT /api/usage-guide"
        } else {
            "GET /api/usage-guide"
        },
        false,
        is_write,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let pool = state.db.pool();
    let active_ver: i32 = sqlx::query_scalar(
        "SELECT COALESCE(MAX(version), 1)::int FROM community.usage_guide_versions",
    )
    .fetch_one(pool)
    .await
    .unwrap_or(1);

    if !is_write {
        let row = sqlx::query_as::<_, UsageGuideRow>(
            "SELECT version, status, context, step, updated_at \
             FROM community.usage_guides \
             WHERE user_id = $1 AND version = $2",
        )
        .bind(session.user.id)
        .bind(active_ver)
        .fetch_optional(pool)
        .await;

        return match row {
            Ok(Some(r)) => (StatusCode::OK, Json(json!({ "version": active_ver, "guide": r }))).into_response(),
            Ok(None) => (StatusCode::OK, Json(json!({ "version": active_ver, "guide": Value::Null }))).into_response(),
            Err(e) => {
            tracing::error!("space_me failed: {e}");
            json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류")
        }
        };
    }

    let Some(Json(payload)) = body else {
        return bad_req("요청 본문이 필요합니다");
    };
    if !matches!(payload.status.as_str(), "active" | "dismissed" | "completed") {
        return bad_req("status 값이 올바르지 않습니다");
    }
    if !VALID_GUIDE_CONTEXTS.contains(&payload.context.as_str()) {
        return bad_req("context 값이 올바르지 않습니다");
    }
    if !(0..=30).contains(&payload.step) {
        return bad_req("step 은 0~30 범위여야 합니다");
    }

    let res = sqlx::query_as::<_, UsageGuideRow>(
        "INSERT INTO community.usage_guides (user_id, version, status, context, step, updated_at) \
         VALUES ($1, $2, $3, $4, $5, now()) \
         ON CONFLICT (user_id, version) DO UPDATE \
            SET status = EXCLUDED.status, \
                context = EXCLUDED.context, \
                step = EXCLUDED.step, \
                updated_at = now() \
         RETURNING version, status, context, step, updated_at",
    )
    .bind(session.user.id)
    .bind(active_ver)
    .bind(&payload.status)
    .bind(&payload.context)
    .bind(payload.step)
    .fetch_one(pool)
    .await;

    match res {
        Ok(r) => (StatusCode::OK, Json(json!({ "version": active_ver, "guide": r }))).into_response(),
        Err(e) => {
            tracing::error!("space_me failed: {e}");
            json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류")
        }
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// 17. guide_journeys_api (GET/PUT/POST /api/guide-journeys)
// ─────────────────────────────────────────────────────────────────────────────

#[derive(Debug, Deserialize)]
pub struct GuideJourneyUpdateBody {
    pub journey: String,
    pub status: String,
    pub page: Option<i16>,
    pub step: Option<i16>,
    pub confirmed_by_user: Option<bool>,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
struct GuideJourneyRow {
    journey: String,
    status: String,
    page: i16,
    step: i16,
    started_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    completed_at: Option<DateTime<Utc>>,
    confirmed_by_user: bool,
}

fn is_valid_journey_slug(s: &str) -> bool {
    let bytes = s.as_bytes();
    (2..=32).contains(&bytes.len())
        && bytes[0].is_ascii_lowercase()
        && bytes[1..]
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
}

/// Lists or updates per-user task guide journeys in `community.guide_journeys` (`GET`/`PUT`/`POST /api/guide-journeys`).
/// Enforces the `guide_journeys_one_active` unique partial index by pausing prior active journeys in the same transaction.
pub async fn guide_journeys_api(
    method: Method,
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    body: Option<Json<GuideJourneyUpdateBody>>,
) -> Response {
    let is_write = matches!(method, Method::PUT | Method::POST);
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.read",
        if is_write {
            "PUT /api/guide-journeys"
        } else {
            "GET /api/guide-journeys"
        },
        false,
        is_write,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let pool = state.db.pool();
    if !is_write {
        let rows = sqlx::query_as::<_, GuideJourneyRow>(
            "SELECT journey, status, page, step, started_at, updated_at, completed_at, confirmed_by_user \
             FROM community.guide_journeys \
             WHERE user_id = $1 \
             ORDER BY updated_at DESC",
        )
        .bind(session.user.id)
        .fetch_all(pool)
        .await;

        return match rows {
            Ok(list) => (StatusCode::OK, Json(json!({ "journeys": list }))).into_response(),
            Err(e) => {
            tracing::error!("space_me failed: {e}");
            json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류")
        }
        };
    }

    let Some(Json(payload)) = body else {
        return bad_req("요청 본문이 필요합니다");
    };
    if !is_valid_journey_slug(&payload.journey) {
        return bad_req("journey 식별자가 올바르지 않습니다");
    }
    if !matches!(
        payload.status.as_str(),
        "active" | "paused" | "completed" | "dismissed"
    ) {
        return bad_req("status 값이 올바르지 않습니다");
    }
    let page = payload.page.unwrap_or(0);
    let step = payload.step.unwrap_or(0);
    if !(0..=9).contains(&page) || !(0..=30).contains(&step) {
        return bad_req("page(0~9) 또는 step(0~30) 범위가 올바르지 않습니다");
    }

    let mut tx = match pool.begin().await {
        Ok(t) => t,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    if payload.status == "active" {
        if sqlx::query(
            "UPDATE community.guide_journeys \
                SET status = 'paused', updated_at = now() \
              WHERE user_id = $1 AND status = 'active' AND journey <> $2",
        )
        .bind(session.user.id)
        .bind(&payload.journey)
        .execute(&mut *tx)
        .await
        .is_err()
        {
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
        }
    }

    let completed_at: Option<DateTime<Utc>> = if payload.status == "completed" {
        Some(Utc::now())
    } else {
        None
    };
    let confirmed = payload.confirmed_by_user.unwrap_or(false);

    let row = match sqlx::query_as::<_, GuideJourneyRow>(
        "INSERT INTO community.guide_journeys \
         (user_id, journey, status, page, step, started_at, updated_at, completed_at, confirmed_by_user) \
         VALUES ($1, $2, $3, $4, $5, now(), now(), $6, $7) \
         ON CONFLICT (user_id, journey) DO UPDATE \
            SET status = EXCLUDED.status, \
                page = EXCLUDED.page, \
                step = EXCLUDED.step, \
                updated_at = now(), \
                completed_at = COALESCE(community.guide_journeys.completed_at, EXCLUDED.completed_at), \
                confirmed_by_user = (community.guide_journeys.confirmed_by_user OR EXCLUDED.confirmed_by_user) \
         RETURNING journey, status, page, step, started_at, updated_at, completed_at, confirmed_by_user",
    )
    .bind(session.user.id)
    .bind(&payload.journey)
    .bind(&payload.status)
    .bind(page)
    .bind(step)
    .bind(completed_at)
    .bind(confirmed)
    .fetch_one(&mut *tx)
    .await
    {
        Ok(r) => r,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    if tx.commit().await.is_err() {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    (StatusCode::OK, Json(json!({ "journey": row }))).into_response()
}

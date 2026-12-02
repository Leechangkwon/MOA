use std::collections::{HashMap, HashSet};
use std::io::{Cursor, Write as _};

use axum::body::Bytes;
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
    community_attachment_titles, community_attachment_wide, community_authz, community_backlinks,
    community_breadcrumb, community_children, community_descendants_differ,
    community_descendants_wider, community_file_refs_ok, community_file_titles,
    community_link_titles, community_mask_anon_page, community_mention_labels,
    community_move_shape, community_next_position, community_page_depth, community_page_is_anon,
    community_page_row, community_page_row_nodoc, community_page_shares, community_page_tags,
    community_project_color, community_record_read, community_record_recent, community_record_view,
    community_rewrite_derived, community_run_without_jit, community_search_pages_where,
    community_space_gate, community_space_row, community_visible_pages_where, doc,
    effective_share_viewer_id, ensure_personal_space, ensure_team_space, load_user_permissions,
    push_board_read_sql, push_share_rank_join, AssigneeCandidateRow, PageRow, SpaceRow,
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
    pub space: Option<i64>,
    pub parent_id: Option<String>,
    pub q: Option<String>,
    pub status: Option<String>,
    pub tag: Option<String>,
    pub sort: Option<String>,
    pub limit: Option<i64>,
    pub offset: Option<i64>,
    pub tree: Option<String>,
    pub shared: Option<String>,
    pub view: Option<String>,
    pub due: Option<String>,
    pub verify: Option<String>,
    pub kind: Option<String>,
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

    let space_filter = query.space_id.or(query.space);
    if let Some(sid) = space_filter {
        match community_space_gate(pool, sid, &session.user, &perms).await {
            Ok((Some(_), true, _)) => {}
            Ok((Some(_), false, reason)) => return json_err(StatusCode::FORBIDDEN, reason),
            Ok((None, _, _)) => return json_err(StatusCode::NOT_FOUND, "공간을 찾을 수 없습니다"),
            Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
        }
    }

    let is_tree = query.tree.as_deref() == Some("1");
    let is_shared_me = query.shared.as_deref() == Some("me");
    let is_projects_view = query.view.as_deref() == Some("projects");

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

    let default_lim = if is_tree { 500 } else { 50 };
    let limit = query.limit.unwrap_or(default_lim).clamp(1, if is_tree { 1000 } else { 200 });
    let offset = query.offset.unwrap_or(0).max(0);
    let is_search = query
        .q
        .as_deref()
        .map(str::trim)
        .is_some_and(|s| !s.is_empty());
    let viewer = session.user.clone();
    let status_out = query.status.clone();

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
                    p.work_item_type, p.approval_state, p.completed_at, \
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
        if is_tree {
            qb.push(" WHERE p.deleted_at IS NULL AND ");
        } else {
            qb.push(" WHERE p.deleted_at IS NULL AND p.database_id IS NULL AND ");
        }

        if is_search || is_projects_view || is_shared_me {
            community_search_pages_where(&mut qb, &viewer, &perms);
        } else {
            community_visible_pages_where(&mut qb, &viewer, &perms);
        }

        if let Some(sid) = space_filter {
            qb.push(" AND (p.space_id = ");
            qb.push_bind(sid);
            qb.push(" OR (p.visibility = 'published' AND p.published_board_id = ");
            qb.push_bind(sid);
            qb.push(" AND p.hidden_at IS NULL))");
        }
        if is_shared_me {
            qb.push(" AND sr.share_rank > 0 AND COALESCE(s.owner_user_id, 0) <> ");
            qb.push_bind(viewer.id);
        }
        if is_projects_view {
            qb.push(" AND dbself.purpose = 'project'");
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
        if let Some(due_f) = query.due.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            let seoul_today = (Utc::now() + Duration::hours(9)).date_naive();
            match due_f {
                "overdue" => {
                    qb.push(" AND p.due_date IS NOT NULL AND p.due_date < ");
                    qb.push_bind(seoul_today);
                    qb.push(" AND COALESCE(p.status, 'todo') <> 'done'");
                }
                "today" => {
                    qb.push(" AND p.due_date = ");
                    qb.push_bind(seoul_today);
                }
                "none" => {
                    qb.push(" AND p.due_date IS NULL");
                }
                _ => {}
            }
        }
        if let Some(vf) = query.verify.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            match vf {
                "verified" => {
                    qb.push(" AND p.verified_at IS NOT NULL AND (p.verify_expires_at IS NULL OR p.verify_expires_at > now())");
                }
                "expired" => {
                    qb.push(" AND p.verified_at IS NOT NULL AND p.verify_expires_at IS NOT NULL AND p.verify_expires_at <= now()");
                }
                "none" => {
                    qb.push(" AND p.verified_at IS NULL");
                }
                _ => {}
            }
        }
        if let Some(kf) = query.kind.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            if matches!(kf, "page" | "procedure" | "dashboard") {
                qb.push(" AND p.page_kind = ");
                qb.push_bind(kf.to_string());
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

    let parent_map: HashMap<i64, Uuid> = rows
        .iter()
        .map(|r| (r.id, r.public_id))
        .collect();

    let items: Vec<Value> = rows
        .into_iter()
        .map(|mut r| {
            if community_page_is_anon(&r) {
                community_mask_anon_page(&mut r, &session.user);
            }
            let mut obj = page_summary_json(&r, &session.user);
            if let Some(m) = obj.as_object_mut() {
                if let Some(pid) = r.parent_page_id.and_then(|id| parent_map.get(&id)) {
                    m.insert("parent_id".to_string(), json!(pid));
                }
            }
            obj
        })
        .collect();
    let total = items.len();

    (
        StatusCode::OK,
        Json(json!({
            "tree": is_tree,
            "pages": items,
            "total": total,
            "space": space_filter,
            "status": status_out,
        })),
    )
        .into_response()
}

fn page_summary_json(r: &PageRow, viewer: &UserRow) -> Value {
    let (can_edit, _) = community_authz::decide_page_change(viewer, r);
    let (can_manage, _) = community_authz::decide_page_manage(viewer, r);
    let excerpt: String = r.plain_text.chars().take(doc::MAX_EXCERPT_CHARS).collect();
    json!({
        "id": r.public_id,
        "public_id": r.public_id,
        "space_id": r.space_id,
        "space_name": r.space_name,
        "space_kind": r.space_kind,
        "title": r.title,
        "icon": r.icon,
        "visibility": r.visibility,
        "status": r.status,
        "due": r.due_date,
        "due_date": r.due_date,
        "start": r.start_date,
        "start_date": r.start_date,
        "work_item_type": r.work_item_type,
        "approval_state": r.approval_state,
        "completed_at": r.completed_at,
        "page_kind": r.page_kind,
        "position": r.position,
        "doc_version": r.doc_version,
        "block_count": r.block_count,
        "view_count": r.view_count,
        "resolved": r.resolved,
        "is_favorite": r.is_favorite,
        "database_id": r.db_self_public_id,
        "db_self_id": r.db_self_public_id,
        "db_self_purpose": r.db_self_purpose,
        "excerpt": excerpt,
        "author_username": r.author_username,
        "author_display_name": r.author_display_name,
        "assignee_username": r.assignee_username,
        "assignee_display_name": r.assignee_display_name,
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
    pub start_date: Option<NaiveDate>,
    pub start: Option<NaiveDate>,
    pub work_item_type: Option<String>,
    pub page_kind: Option<String>,
    pub database: Option<bool>,
    pub preset: Option<String>,
    pub my_tasks: Option<bool>,
    pub due: Option<NaiveDate>,
    pub properties: Option<Value>,
    pub template_id: Option<String>,
}

/// Ensures caller's personal `my_tasks` ("내 할 일") project exists and returns `(proj_page_id, db_id)`.
async fn ensure_my_tasks_project(
    pool: &sqlx::PgPool,
    user: &UserRow,
    personal_space: &SpaceRow,
) -> Result<(i64, i64), sqlx::Error> {
    #[derive(sqlx::FromRow)]
    struct ExistingMt {
        page_id: i64,
        db_id: Option<i64>,
        space_id: i64,
        deleted_at: Option<DateTime<Utc>>,
    }
    if let Some(ex) = sqlx::query_as::<_, ExistingMt>(
        "SELECT mt.page_id, d.id AS db_id, p.space_id, p.deleted_at \
           FROM community.my_tasks_projects mt \
           JOIN community.pages p ON p.id = mt.page_id \
           LEFT JOIN community.databases d ON d.page_id = p.id \
          WHERE mt.user_id = $1",
    )
    .bind(user.id)
    .fetch_optional(pool)
    .await?
    {
        if ex.deleted_at.is_none() && ex.space_id == personal_space.id {
            if let Some(did) = ex.db_id {
                return Ok((ex.page_id, did));
            }
        }
        let _ = sqlx::query("DELETE FROM community.my_tasks_projects WHERE user_id = $1")
            .bind(user.id)
            .execute(pool)
            .await;
    }

    let mut tx = pool.begin().await?;
    let pos = community_next_position(&mut *tx, personal_space.id, None).await?;
    let empty_doc = doc::empty_doc();
    let mt_title = "내 할 일";
    let (tsv_input, _) = index_text(&[mt_title, ""]);
    let proj_page_id: i64 = sqlx::query_scalar(
        "INSERT INTO community.pages \
         (space_id, parent_page_id, position, title, visibility, doc, doc_version, \
          plain_text, search_tsv, block_count, page_kind, author_id, last_edited_by) \
         VALUES ($1, NULL, $2, $3, 'private', $4, 1, '', to_tsvector('simple', $5), 0, 'page', $6, $6) \
         RETURNING id",
    )
    .bind(personal_space.id)
    .bind(pos)
    .bind(mt_title)
    .bind(&empty_doc)
    .bind(&tsv_input)
    .bind(user.id)
    .fetch_one(&mut *tx)
    .await?;

    let views_val = Value::Array(crate::db_props::project_views_raw());
    let db_id: i64 = sqlx::query_scalar(
        "INSERT INTO community.databases (page_id, schema, views, created_by, purpose) \
         VALUES ($1, '[]'::jsonb, $2, $3, 'my_tasks') \
         RETURNING id",
    )
    .bind(proj_page_id)
    .bind(&views_val)
    .bind(user.id)
    .fetch_one(&mut *tx)
    .await?;

    match sqlx::query(
        "INSERT INTO community.my_tasks_projects (user_id, page_id) VALUES ($1, $2)",
    )
    .bind(user.id)
    .bind(proj_page_id)
    .execute(&mut *tx)
    .await
    {
        Ok(_) => {
            tx.commit().await?;
            Ok((proj_page_id, db_id))
        }
        Err(e) if e.as_database_error().is_some_and(|d| d.code().as_deref() == Some("23505")) => {
            let _ = tx.rollback().await;
            let row = sqlx::query_as::<_, ExistingMt>(
                "SELECT mt.page_id, d.id AS db_id, p.space_id, p.deleted_at \
                   FROM community.my_tasks_projects mt \
                   JOIN community.pages p ON p.id = mt.page_id \
                   LEFT JOIN community.databases d ON d.page_id = p.id \
                  WHERE mt.user_id = $1",
            )
            .bind(user.id)
            .fetch_one(pool)
            .await?;
            Ok((row.page_id, row.db_id.unwrap_or(0)))
        }
        Err(e) => Err(e),
    }
}

/// Creates a new page in a personal, team, or board space (`POST /api/pages`).
pub async fn pages_create(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    raw_bytes: Bytes,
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

    let idem_key = match crate::work_asana_handlers::extract_idempotency_key(&headers) {
        Ok(k) => k,
        Err(resp) => return resp,
    };
    let raw_val: Value = match serde_json::from_slice(&raw_bytes) {
        Ok(v) => v,
        Err(_) => return bad_req("JSON 요청 본문이 올바르지 않습니다"),
    };
    let body: PageCreateBody = match serde_json::from_value(raw_val.clone()) {
        Ok(b) => b,
        Err(_) => return bad_req("요청 필드 형식이 올바르지 않습니다"),
    };

    let pool = state.db.pool();
    let req_hash = crate::work_asana_handlers::request_body_hash(&raw_val);
    if let Some(k) = idem_key {
        match crate::work_asana_handlers::idempotency_check(
            pool,
            session.user.id,
            "POST /api/pages",
            k,
            &req_hash,
        )
        .await
        {
            Ok(Some(cached)) => return cached,
            Ok(None) => {}
            Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
        }
    }

    if let Some(ref raw_t) = body.title {
        if raw_t.trim().is_empty() {
            return bad_req("제목은 비워 둘 수 없습니다");
        }
    }

    let is_my_tasks = body.my_tasks == Some(true);
    if is_my_tasks
        && (body.space_id.is_some()
            || body.parent_id.is_some()
            || body.database == Some(true)
            || body.preset.is_some())
    {
        return bad_req("내 할 일 빠른 추가에는 title·due 외에 다른 위치 옵션을 같이 보낼 수 없습니다");
    }

    let eff_due = body.due_date.or(body.due);
    let eff_start = body.start_date.or(body.start);
    if let (Some(s), Some(d)) = (eff_start, eff_due) {
        if s > d {
            return bad_req("시작 예정일이 기한보다 늦어요");
        }
    }

    let work_item_type = match body.work_item_type.as_deref().map(str::trim) {
        None | Some("") => "task",
        Some(wt) if matches!(wt, "task" | "milestone" | "approval") => wt,
        Some(_) => return bad_req("work_item_type 값이 올바르지 않습니다"),
    };
    let initial_approval_state: Option<&str> = if work_item_type == "approval" {
        Some("pending")
    } else {
        None
    };

    let mut inferred_parent: Option<crate::shared_sql::PageRow> = None;
    let space = if is_my_tasks {
        match ensure_personal_space(pool, &session.user).await {
            Ok((s, _)) => s,
            Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
        }
    } else if let Some(sid) = body.space_id {
        match community_space_row(pool, sid).await {
            Ok(Some(s)) => s,
            Ok(None) => return json_err(StatusCode::NOT_FOUND, "공간을 찾을 수 없습니다"),
            Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
        }
    } else if let Some(pid_raw) = body
        .parent_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let Some(pid_uuid) = parse_uuid_str(pid_raw) else {
            return bad_req("parent_id 형식이 올바르지 않습니다");
        };
        let p = match community_page_row_nodoc(pool, pid_uuid, &session.user).await {
            Ok(Some(r)) => r,
            Ok(None) => return json_err(StatusCode::NOT_FOUND, "상위 페이지를 찾을 수 없습니다"),
            Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
        };
        let s = match community_space_row(pool, p.space_id).await {
            Ok(Some(s)) => s,
            Ok(None) => return json_err(StatusCode::NOT_FOUND, "공간을 찾을 수 없습니다"),
            Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
        };
        inferred_parent = Some(p);
        s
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

    let mut parent_id_override: Option<i64> = None;
    let mut parent_db_id_override: Option<i64> = None;
    if is_my_tasks {
        match ensure_my_tasks_project(pool, &session.user, &space).await {
            Ok((pid, did)) => {
                parent_id_override = Some(pid);
                parent_db_id_override = Some(did);
            }
            Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
        }
    }

    let parent_row = if let Some(pid_raw) = body.parent_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        if space.kind == "board" {
            return bad_req("게시판에는 하위 페이지를 만들 수 없습니다");
        }
        let p = if let Some(pre) = inferred_parent.take() {
            pre
        } else {
            let Some(pid_uuid) = parse_uuid_str(pid_raw) else {
                return bad_req("parent_id 형식이 올바르지 않습니다");
            };
            match community_page_row_nodoc(pool, pid_uuid, &session.user).await {
                Ok(Some(r)) => r,
                Ok(None) => return json_err(StatusCode::NOT_FOUND, "상위 페이지를 찾을 수 없습니다"),
                Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
            }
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
            let req_vis = body.visibility.as_deref().unwrap_or_else(|| {
                parent_row
                    .as_ref()
                    .and_then(|par| community_authz::base_visibility(par))
                    .unwrap_or("private")
            });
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
    let eff_status: Option<String> = if is_my_tasks {
        Some(body.status.clone().unwrap_or_else(|| "todo".to_string()))
    } else {
        body.status.clone()
    };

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

    let mut parent_db_id: Option<i64> = parent_db_id_override;
    let mut row_props_json: Option<Value> = if is_my_tasks { Some(json!({})) } else { None };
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

    let parent_id = parent_id_override.or_else(|| parent_row.as_ref().map(|p| p.id));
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
          plain_text, search_tsv, block_count, status, due_date, start_date, work_item_type, approval_state, \
          page_kind, database_id, properties, author_id, last_edited_by) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, 1, $9, to_tsvector('simple', $10), $11, $12, $13, $14, $15, $16, $17, $18, $19, $20, $20) \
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
    .bind(&eff_status)
    .bind(eff_due)
    .bind(eff_start)
    .bind(work_item_type)
    .bind(initial_approval_state)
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

    let triggered_rules = if !is_db_create {
        if let Some(db_id) = parent_db_id {
            let init_sec = row_props_json
                .as_ref()
                .and_then(|v| v.get("section"))
                .and_then(Value::as_str)
                .map(str::to_string);
            crate::project_rules_handlers::run_matching_project_rules(
                pool,
                created.public_id,
                &session.user,
                &perms,
                crate::project_rules_handlers::RuleEvent::TaskAdded {
                    database_id: db_id,
                    section: init_sec.as_deref(),
                },
            )
            .await
        } else {
            Vec::new()
        }
    } else {
        Vec::new()
    };

    let row = match community_page_row(pool, created.public_id, &session.user).await {
        Ok(Some(r)) => r,
        _ => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };
    let resp_json = json!({
        "page": page_detail_json(&row, &session.user, Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new()),
        "my_tasks": is_my_tasks,
        "status": row.status,
        "due": row.due_date,
        "start": row.start_date,
        "work_item_type": row.work_item_type,
        "approval_state": row.approval_state,
        "triggered_rules": triggered_rules,
    });
    if let Some(k) = idem_key {
        crate::work_asana_handlers::idempotency_store(
            pool,
            session.user.id,
            "POST /api/pages",
            k,
            &req_hash,
            StatusCode::CREATED,
            &resp_json,
        )
        .await;
    }
    (StatusCode::CREATED, Json(resp_json)).into_response()
}

// ─────────────────────────────────────────────────────────────────────────────
// 6. pages_get (GET /api/pages/{id})
// ─────────────────────────────────────────────────────────────────────────────

/// Reads a full community page with breadcrumbs, children, tags, shares, and backlinks (`GET /api/pages/{id}`).
/// Reads a full community page with breadcrumbs, children, tags, shares, backlinks, and Asana work context (`GET /api/pages/{id}`).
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
            "page.read",
            Some("page"),
            Some(row.id),
            Some(&row.title),
            "deny",
            Some(reason),
            Some(&json!({ "public_id": public_id.to_string() })),
            "페이지 조회 거부",
        )
        .await;
        if reason == "not_owner" {
            return json_err(StatusCode::FORBIDDEN, crate::authz::authz_error_message(reason));
        }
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

    let is_anon = community_page_is_anon(&row);
    let auth_user = crate::db_props::to_auth_user_from_row(&session.user);
    let auth_page = crate::db_props::to_auth_page_row(&row);
    let may_write = can_community_write(&session.user.role);
    let can_edit = may_write && community_authz::decide_page_change(&session.user, &row).0;
    let can_manage = may_write && community_authz::decide_page_manage(&session.user, &row).0;
    let can_export = community_authz::decide_page_export(&session.user, &row).0;
    let can_assign = may_write && crate::authz::decide_page_assign(&auth_user, &auth_page, &perms).0;
    let can_comment = may_write && crate::authz::decide_comment_create(&auth_user, &auth_page).0;
    let can_set_visibility = may_write && community_authz::decide_visibility_change(&session.user, &row, "internal").0;
    let can_set_properties = can_edit && row.space_kind != "board";
    let can_share = may_write && crate::authz::decide_page_share(&auth_user, &auth_page).0;
    let can_handover = may_write && crate::authz::decide_page_handover(&auth_user, &auth_page).0;
    let can_publish = may_write && crate::authz::decide_publish(&auth_user, &auth_page, None).0;
    let can_unpublish = may_write && crate::authz::decide_unpublish(&auth_user, &auth_page).0;
    let can_hide = may_write && crate::authz::decide_hide(&auth_user, &auth_page).0;
    let can_resolve = can_edit;
    let can_tag = can_edit;
    let can_view_reads = crate::authz::decide_reads_view(&auth_user, &auth_page).0;
    let can_web_publish = may_write && crate::authz::decide_web_publish(&auth_user, &auth_page).0;
    let can_suggest = may_write && crate::authz::decide_suggestion_create(&auth_user, &auth_page, &perms).0;

    let assignee_can_edit: Option<bool> = if let Some(aid) = row.assignee_id {
        if let Ok(Some(target_u)) = crate::db_props::community_user_by_id(pool, aid).await {
            if let Ok(Some(target_r)) = community_page_row_nodoc(pool, row.public_id, &target_u).await {
                let ta = crate::db_props::to_auth_user_from_row(&target_u);
                let tp = crate::db_props::to_auth_page_row(&target_r);
                Some(crate::authz::decide_assign_target(Some(&ta), &tp, &perms).0)
            } else {
                Some(false)
            }
        } else {
            Some(false)
        }
    } else {
        None
    };

    let task_dates = crate::db_props::community_task_dates(pool, &[row.public_id])
        .await
        .unwrap_or_default()
        .remove(&row.public_id);
    let started = task_dates.as_ref().and_then(|td| td.started.clone());
    let finished = task_dates.as_ref().and_then(|td| td.finished.clone());

    let doc_ref = row.doc.clone().unwrap_or_else(doc::empty_doc);
    let extracted = doc::extract_doc(&doc_ref);
    let file_titles_raw = community_file_titles(pool, &extracted.tbox_file_refs, &session.user, &perms)
        .await
        .unwrap_or_default();
    let att_titles_raw = community_attachment_titles(pool, &extracted.attachment_refs, row.id)
        .await
        .unwrap_or_default();
    let mut link_ids = extracted.mention_page_ids.clone();
    for (_, to_id) in &extracted.link_refs {
        if !link_ids.contains(to_id) {
            link_ids.push(*to_id);
        }
    }
    let link_titles_raw = community_link_titles(pool, &link_ids, &session.user)
        .await
        .unwrap_or_default();
    let mention_labels_raw = community_mention_labels(pool, &extracted.mention_user_ids, &session.user)
        .await
        .unwrap_or_default();
    let embed_hosts = crate::shared_sql::community_embed_hosts_allowed(pool)
        .await
        .unwrap_or_default();

    let mut child_titles_map = serde_json::Map::new();
    for ch in &children {
        child_titles_map.insert(
            ch.public_id.to_string(),
            json!({ "id": ch.public_id, "title": ch.title, "icon": ch.icon }),
        );
    }
    let mut file_titles_map = serde_json::Map::new();
    for (u, info) in &file_titles_raw {
        file_titles_map.insert(
            u.to_string(),
            json!({
                "id": info.public_id,
                "original_name": info.original_name,
                "size_bytes": info.size_bytes,
                "mime": info.mime,
                "scan_status": info.scan_status,
            }),
        );
    }
    let mut att_titles_map = serde_json::Map::new();
    for (u, info) in &att_titles_raw {
        att_titles_map.insert(
            u.to_string(),
            json!({
                "id": info.public_id,
                "original_name": info.original_name,
                "ext": info.ext,
                "mime": info.mime,
                "size_bytes": info.size_bytes,
                "scan_status": info.scan_status,
                "has_sensitive": info.has_sensitive,
            }),
        );
    }
    let mut link_titles_map = serde_json::Map::new();
    for (u, info) in &link_titles_raw {
        link_titles_map.insert(
            u.to_string(),
            json!({ "id": info.public_id, "title": info.title, "icon": info.icon }),
        );
    }
    let mut mention_labels_map = serde_json::Map::new();
    for (uid, lbl) in &mention_labels_raw {
        mention_labels_map.insert(uid.to_string(), Value::String(lbl.clone()));
    }

    let row_meta = if let Some(db_uuid) = row.db_row_public_id {
        if let Ok(Some(db_row)) = crate::db_props::community_db_row(pool, db_uuid).await {
            let schema = crate::db_props::community_db_schema_of(Some(&db_row.schema));
            let values = crate::db_props::community_db_values_out(&schema, row.properties.as_ref());
            let (rel_titles, db_file_titles) =
                crate::db_props::community_db_ref_titles(pool, &schema, &[&values], &session.user, &perms)
                    .await
                    .unwrap_or_default();
            Some(json!({
                "database_id": db_row.public_id,
                "project_id": row.db_row_page_public_id,
                "project_title": row.db_row_title,
                "purpose": db_row.purpose,
                "schema": schema,
                "values": values,
                "can_edit": can_edit,
                "relation_titles": rel_titles,
                "file_titles": db_file_titles,
            }))
        } else {
            None
        }
    } else {
        None
    };

    #[derive(sqlx::FromRow)]
    struct LatestWb {
        public_id: Uuid,
        kind: String,
        version_no: i32,
        state: String,
    }
    let wb_row = sqlx::query_as::<_, LatestWb>(
        "SELECT public_id, kind, version_no, state \
           FROM community.whiteboards \
          WHERE page_id = $1 \
          ORDER BY version_no DESC LIMIT 1",
    )
    .bind(row.id)
    .fetch_optional(pool)
    .await
    .ok()
    .flatten();

    let collaborators = crate::work_asana_handlers::load_collaborators_json(pool, row.id).await;
    let projects = crate::work_asana_handlers::load_visible_task_projects_json(pool, &row, &session.user).await;
    let dependencies = crate::work_asana_handlers::load_visible_dependencies_json(pool, &row, &session.user).await;

    let mut page_val = page_detail_json(
        &row,
        &session.user,
        breadcrumbs.clone(),
        children.clone(),
        tags.clone(),
        shares.clone(),
        backlinks.clone(),
    );
    if let Some(m) = page_val.as_object_mut() {
        let parent_obj = breadcrumbs.last().map(|b| {
            json!({ "id": b.public_id, "public_id": b.public_id, "title": b.title, "icon": b.icon })
        });
        m.insert("parent".to_string(), parent_obj.map(Value::from).unwrap_or(Value::Null));
        m.insert(
            "owner".to_string(),
            row.owner_username
                .as_ref()
                .map(|u| {
                    json!({
                        "username": u,
                        "display_name": row.owner_display_name.clone().unwrap_or_else(|| u.clone()),
                    })
                })
                .unwrap_or(Value::Null),
        );
        m.insert(
            "assignee".to_string(),
            row.assignee_username
                .as_ref()
                .map(|u| {
                    json!({
                        "username": u,
                        "display_name": row.assignee_display_name.clone().unwrap_or_else(|| u.clone()),
                    })
                })
                .unwrap_or(Value::Null),
        );
    }

    let bc_items: Vec<Value> = breadcrumbs
        .iter()
        .map(|b| json!({ "id": b.public_id, "public_id": b.public_id, "title": b.title, "icon": b.icon }))
        .collect();
    let ch_items: Vec<Value> = children
        .iter()
        .map(|c| {
            json!({
                "id": c.public_id,
                "public_id": c.public_id,
                "title": c.title,
                "icon": c.icon,
                "visibility": c.visibility,
                "status": c.status,
                "page_kind": c.page_kind,
                "has_children": c.has_children,
            })
        })
        .collect();
    let writer_obj = if is_anon {
        None
    } else {
        row.author_username.as_ref().map(|u| {
            json!({
                "username": u,
                "display_name": row.author_display_name.clone().unwrap_or_else(|| u.clone()),
            })
        })
    };
    let board_obj = if row.space_kind == "board" {
        Some(json!({
            "id": row.space_id,
            "kind": "post",
            "name": row.space_name,
            "access_level": row.space_access_level,
            "board_kind": row.space_board_kind,
            "area": row.space_area,
        }))
    } else {
        row.published_board_id.map(|bid| {
            json!({
                "id": bid,
                "kind": "published",
                "name": row.pub_name,
                "access_level": row.pub_access_level,
                "board_kind": row.pub_board_kind,
                "area": row.pub_area,
            })
        })
    };

    let db_obj = row.db_self_public_id.map(|db_uuid| {
        let parsed_schema = crate::db_props::community_db_schema_of(row.db_self_schema.as_ref());
        let parsed_views = crate::db_props::community_db_views_of(row.db_self_views.as_ref(), &parsed_schema);
        json!({
            "id": db_uuid.to_string(),
            "schema": parsed_schema,
            "views": parsed_views,
            "purpose": row.db_self_purpose,
            "color": row.db_self_color.as_deref().map(|c| community_project_color(row.id, Some(c))),
            "can_add_rows": can_edit,
            "can_manage_schema": can_manage,
        })
    });

    let mut template_scopes = Vec::new();
    if can_manage && row.space_kind == "personal" {
        template_scopes.push("personal");
    } else if can_manage && row.space_kind == "team" {
        template_scopes.push("team");
    }
    if can_manage && moa_core::authz::can_admin(&session.user.role) {
        template_scopes.push("internal");
    }

    (
        StatusCode::OK,
        Json(json!({
            "page": page_val,
            "granted_by": reason,
            "can_edit": can_edit,
            "can_assign": can_assign,
            "can_manage": can_manage,
            "can_comment": can_comment,
            "can_export": can_export,
            "can_set_visibility": can_set_visibility,
            "can_set_properties": can_set_properties,
            "can_share": can_share,
            "can_handover": can_handover,
            "can_publish": can_publish,
            "can_unpublish": can_unpublish,
            "can_hide": can_hide,
            "can_resolve": can_resolve,
            "can_tag": can_tag,
            "can_view_reads": can_view_reads,
            "can_web_publish": can_web_publish,
            "can_suggest": can_suggest,
            "assignee_can_edit": assignee_can_edit,
            "due": row.due_date,
            "start": row.start_date,
            "started": started,
            "finished": finished,
            "completed_at": row.completed_at,
            "work_item_type": row.work_item_type,
            "approval_state": row.approval_state,
            "space": {
                "id": row.space_id,
                "kind": row.space_kind,
                "name": row.space_name,
                "access_level": row.space_access_level,
                "notice": row.space_notice,
                "board_kind": row.space_board_kind,
                "area": row.space_area,
            },
            "writer": writer_obj,
            "board": board_obj,
            "breadcrumb": bc_items,
            "breadcrumbs": bc_items,
            "children": ch_items,
            "database": db_obj,
            "row": row_meta,
            "file_titles": Value::Object(file_titles_map),
            "attachment_titles": Value::Object(att_titles_map),
            "link_titles": Value::Object(link_titles_map),
            "child_titles": Value::Object(child_titles_map),
            "mention_labels": Value::Object(mention_labels_map),
            "template_scopes": template_scopes,
            "whiteboard": wb_row.map(|w| json!({
                "id": w.public_id,
                "public_id": w.public_id,
                "kind": w.kind,
                "version_no": w.version_no,
                "state": w.state,
                "can_edit": can_edit,
            })),
            "embeds": {
                "hosts": embed_hosts,
                "frames": false,
            },
            "collaborators": collaborators,
            "projects": projects,
            "dependencies": dependencies,
            "tags": tags,
            "shares": shares,
            "backlinks": backlinks,
            "view_count": row.view_count,
            "resolved": row.resolved,
            "is_favorite": row.is_favorite,
            "editors": Vec::<Value>::new(),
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
        "public_id": r.public_id,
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
        "due": r.due_date,
        "due_date": r.due_date,
        "start": r.start_date,
        "start_date": r.start_date,
        "work_item_type": r.work_item_type,
        "approval_state": r.approval_state,
        "completed_at": r.completed_at,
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
        let dv = match body.doc_version {
            Some(v) => v,
            None if body.doc.is_none() => current.doc_version,
            None => return bad_req("문서 저장 시 doc_version이 필요합니다"),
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

/// Updates fixed page properties (`status`, `due`/`due_date`, `start`/`start_date`, `assignee`/`assignee_id`,
/// `work_item_type`, `approval_state`, `auto_shift`, `resolved`, `kind`/`page_kind`, `verify`)
/// without bumping `pages.updated_at` and records immutable `community.page_property_events` rows (`PATCH /api/pages/{id}/properties`).
pub async fn pages_properties(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(id_str): AxumPath<String>,
    raw_bytes: Bytes,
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

    let Ok(val) = serde_json::from_slice::<Value>(&raw_bytes) else {
        return bad_req("JSON 본문이 올바르지 않습니다");
    };
    let Some(obj) = val.as_object() else {
        return bad_req("JSON 객체가 필요합니다");
    };
    const ALLOWED_PROP_KEYS: &[&str] = &[
        "status",
        "due",
        "due_date",
        "start",
        "start_date",
        "assignee",
        "assignee_id",
        "work_item_type",
        "approval_state",
        "auto_shift",
        "page_kind",
        "kind",
        "resolved",
        "verify",
    ];
    for key in obj.keys() {
        if !ALLOWED_PROP_KEYS.contains(&key.as_str()) {
            return bad_req("바꿀 수 없는 속성 키가 들어 있습니다");
        }
    }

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
    let perms = load_user_permissions(pool, &session.user.role)
        .await
        .unwrap_or_default();

    let next_status: Option<Option<String>> = match obj.get("status") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(Value::String(s)) if s.trim().is_empty() => Some(None),
        Some(Value::String(s)) if doc::is_valid_status(s.trim()) => {
            Some(Some(s.trim().to_string()))
        }
        _ => return bad_req("status 값이 올바르지 않습니다"),
    };

    let raw_due = obj.get("due").or_else(|| obj.get("due_date"));
    let next_due: Option<Option<NaiveDate>> = match raw_due {
        None => None,
        Some(Value::Null) => Some(None),
        Some(Value::String(s)) if s.trim().is_empty() => Some(None),
        Some(Value::String(s)) => match NaiveDate::parse_from_str(s.trim(), "%Y-%m-%d") {
            Ok(d) => Some(Some(d)),
            Err(_) => return bad_req("마감일 형식이 올바르지 않습니다(YYYY-MM-DD)"),
        },
        _ => return bad_req("마감일 형식이 올바르지 않습니다"),
    };

    let raw_start = obj.get("start").or_else(|| obj.get("start_date"));
    let next_start: Option<Option<NaiveDate>> = match raw_start {
        None => None,
        Some(Value::Null) => Some(None),
        Some(Value::String(s)) if s.trim().is_empty() => Some(None),
        Some(Value::String(s)) => match NaiveDate::parse_from_str(s.trim(), "%Y-%m-%d") {
            Ok(d) => Some(Some(d)),
            Err(_) => return bad_req("시작일 형식이 올바르지 않습니다(YYYY-MM-DD)"),
        },
        _ => return bad_req("시작일 형식이 올바르지 않습니다"),
    };

    let eff_start = next_start.unwrap_or(row.start_date);
    let eff_due = next_due.unwrap_or(row.due_date);
    if let (Some(s), Some(d)) = (eff_start, eff_due) {
        if s > d {
            return bad_req("시작 예정일이 기한보다 늦어요");
        }
    }

    let mut next_assignee: Option<Option<(i64, String)>> = None;
    if obj.contains_key("assignee") || obj.contains_key("assignee_id") {
        let auth_actor = crate::db_props::to_auth_user_from_row(&session.user);
        let auth_page = crate::db_props::to_auth_page_row(&row);
        let (may_assign, assign_reason) =
            crate::authz::decide_page_assign(&auth_actor, &auth_page, &perms);
        if !may_assign {
            return json_err(
                StatusCode::FORBIDDEN,
                crate::authz::authz_error_message(assign_reason),
            );
        }
        let target_opt: Option<UserRow> = if let Some(val) = obj.get("assignee") {
            match val {
                Value::Null => None,
                Value::String(s) if s.trim().is_empty() => None,
                Value::String(s) => match crate::db_props::community_user_by_name(pool, &s.trim().to_lowercase()).await {
                    Ok(Some(u)) => Some(u),
                    Ok(None) => return bad_req("이 사람에게는 맡길 수 없어요"),
                    Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
                },
                _ => return bad_req("assignee 형식이 올바르지 않습니다"),
            }
        } else if let Some(val) = obj.get("assignee_id") {
            match val {
                Value::Null => None,
                Value::Number(n) => {
                    let Some(uid) = n.as_i64().filter(|v| *v > 0) else {
                        return bad_req("assignee_id 값이 올바르지 않습니다");
                    };
                    match crate::db_props::community_user_by_id(pool, uid).await {
                        Ok(Some(u)) => Some(u),
                        Ok(None) => return bad_req("이 사람에게는 맡길 수 없어요"),
                        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
                    }
                }
                _ => return bad_req("assignee_id 형식이 올바르지 않습니다"),
            }
        } else {
            None
        };

        if let Some(target) = target_opt {
            let Ok(Some(target_row)) = community_page_row_nodoc(pool, public_id, &target).await else {
                return bad_req("이 사람에게는 맡길 수 없어요");
            };
            let ta = crate::db_props::to_auth_user_from_row(&target);
            let tp = crate::db_props::to_auth_page_row(&target_row);
            if !crate::authz::decide_assign_target(Some(&ta), &tp, &perms).0 {
                return bad_req("이 사람에게는 맡길 수 없어요");
            }
            next_assignee = Some(Some((target.id, target.username)));
        } else {
            next_assignee = Some(None);
        }
    }

    let next_work_type: Option<String> = match obj.get("work_item_type") {
        None => None,
        Some(Value::String(s)) if matches!(s.trim(), "task" | "milestone" | "approval") => {
            Some(s.trim().to_string())
        }
        _ => return bad_req("work_item_type 값이 올바르지 않습니다"),
    };

    let mut next_approval_state: Option<Option<String>> = match obj.get("approval_state") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(Value::String(s)) if s.trim().is_empty() => Some(None),
        Some(Value::String(s))
            if matches!(
                s.trim(),
                "pending" | "approved" | "changes_requested" | "rejected"
            ) =>
        {
            Some(Some(s.trim().to_string()))
        }
        _ => return bad_req("approval_state 값이 올바르지 않습니다"),
    };
    if next_work_type.as_deref() == Some("approval") && next_approval_state.is_none() && row.approval_state.is_none() {
        next_approval_state = Some(Some("pending".to_string()));
    }

    let raw_kind = obj.get("kind").or_else(|| obj.get("page_kind"));
    let next_kind: Option<String> = match raw_kind {
        None => None,
        Some(Value::String(s)) if matches!(s.trim(), "page" | "procedure" | "dashboard") => {
            Some(s.trim().to_string())
        }
        _ => return bad_req("page_kind 값이 올바르지 않습니다"),
    };

    let next_resolved: Option<bool> = match obj.get("resolved") {
        None => None,
        Some(Value::Bool(b)) => Some(*b),
        _ => return bad_req("resolved 값이 올바르지 않습니다"),
    };

    let auto_shift = obj.get("auto_shift").and_then(Value::as_bool).unwrap_or(false);

    let mut tx = match pool.begin().await {
        Ok(t) => t,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    if let Some(ref st_opt) = next_status {
        if *st_opt != row.status {
            let next_completed = if st_opt.as_deref() == Some("done") {
                Some(Utc::now())
            } else {
                None
            };
            if sqlx::query(
                "UPDATE community.pages SET status = $1, completed_at = $2 WHERE id = $3",
            )
            .bind(st_opt)
            .bind(next_completed)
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

    let mut dates_changed = false;
    if let Some(ref d_opt) = next_due {
        if *d_opt != row.due_date {
            dates_changed = true;
            if sqlx::query("UPDATE community.pages SET due_date = $1 WHERE id = $2")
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
            dates_changed = true;
            if sqlx::query("UPDATE community.pages SET start_date = $1 WHERE id = $2")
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

    let mut assigned_target_id: Option<i64> = None;
    if let Some(ref a_opt) = next_assignee {
        let new_aid = a_opt.as_ref().map(|(id, _)| *id);
        if new_aid != row.assignee_id {
            if sqlx::query("UPDATE community.pages SET assignee_id = $1 WHERE id = $2")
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
            if let Some(aid) = new_aid {
                if aid != session.user.id {
                    assigned_target_id = Some(aid);
                }
            }
        }
    }

    if let Some(ref wt) = next_work_type {
        if wt != &row.work_item_type {
            if sqlx::query("UPDATE community.pages SET work_item_type = $1 WHERE id = $2")
                .bind(wt)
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
                "work_type",
                Some(row.work_item_type.as_str()),
                Some(wt.as_str()),
                session.user.id,
            )
            .await;
        }
    }

    let mut approval_changed = false;
    if let Some(ref ap_opt) = next_approval_state {
        if *ap_opt != row.approval_state {
            approval_changed = true;
            if sqlx::query("UPDATE community.pages SET approval_state = $1 WHERE id = $2")
                .bind(ap_opt)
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
                "approval",
                row.approval_state.as_deref(),
                ap_opt.as_deref(),
                session.user.id,
            )
            .await;
        }
    }

    if let Some(ref pk) = next_kind {
        if pk != &row.page_kind {
            if sqlx::query("UPDATE community.pages SET page_kind = $1 WHERE id = $2")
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

    if let Some(res_flag) = next_resolved {
        if res_flag != row.resolved {
            if sqlx::query("UPDATE community.pages SET resolved = $1 WHERE id = $2")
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

    let shifted = if auto_shift && dates_changed {
        crate::work_asana_handlers::auto_shift_successors_in_tx(
            &mut tx,
            row.id,
            eff_start,
            eff_due,
            session.user.id,
        )
        .await
        .unwrap_or(0)
    } else {
        0
    };

    if tx.commit().await.is_err() {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    let mut notified = HashSet::new();
    notified.insert(session.user.id);
    if let Some(target_uid) = assigned_target_id {
        let _ = crate::comments_notify::community_notify(
            pool,
            target_uid,
            "assigned",
            Some(session.user.id),
            Some(row.id),
            None,
            None,
            None,
        )
        .await;
        notified.insert(target_uid);
    }
    if approval_changed {
        if let Some(author_uid) = row.author_id {
            if !notified.contains(&author_uid) {
                let _ = crate::comments_notify::community_notify(
                    pool,
                    author_uid,
                    "approval",
                    Some(session.user.id),
                    Some(row.id),
                    None,
                    None,
                    None,
                )
                .await;
                notified.insert(author_uid);
            }
        }
    }
    if next_status.is_some() || approval_changed {
        crate::work_asana_handlers::notify_collaborators(
            pool,
            &row,
            session.user.id,
            if approval_changed { "approval" } else { "collaborator" },
            None,
            &notified,
        )
        .await;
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
        Some(&json!({ "public_id": public_id.to_string(), "auto_shifted": shifted })),
        "페이지 속성 변경",
    )
    .await;

    let triggered_rules = if let Some(ref st_opt) = next_status {
        if *st_opt != row.status {
            crate::project_rules_handlers::run_matching_project_rules(
                pool,
                public_id,
                &session.user,
                &perms,
                crate::project_rules_handlers::RuleEvent::StatusChanged {
                    old_status: row.status.as_deref(),
                    new_status: st_opt.as_deref(),
                },
            )
            .await
        } else {
            Vec::new()
        }
    } else {
        Vec::new()
    };

    let updated = match community_page_row_nodoc(pool, public_id, &session.user).await {
        Ok(Some(r)) => r,
        _ => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };
    let task_dates = crate::db_props::community_task_dates(pool, &[updated.public_id])
        .await
        .unwrap_or_default()
        .remove(&updated.public_id);

    let assignee_can_edit: Option<bool> = if let Some(aid) = updated.assignee_id {
        if let Ok(Some(target_u)) = crate::db_props::community_user_by_id(pool, aid).await {
            if let Ok(Some(target_r)) = community_page_row_nodoc(pool, updated.public_id, &target_u).await {
                let ta = crate::db_props::to_auth_user_from_row(&target_u);
                let tp = crate::db_props::to_auth_page_row(&target_r);
                Some(crate::authz::decide_assign_target(Some(&ta), &tp, &perms).0)
            } else {
                Some(false)
            }
        } else {
            Some(false)
        }
    } else {
        None
    };

    (
        StatusCode::OK,
        Json(json!({
            "page": page_summary_json(&updated, &session.user),
            "status": updated.status,
            "due": updated.due_date,
            "start": updated.start_date,
            "started": task_dates.as_ref().and_then(|t| t.started.clone()),
            "finished": task_dates.as_ref().and_then(|t| t.finished.clone()),
            "work_item_type": updated.work_item_type,
            "approval_state": updated.approval_state,
            "completed_at": updated.completed_at,
            "assignee": updated.assignee_username.as_ref().map(|u| json!({
                "username": u,
                "display_name": updated.assignee_display_name.clone().unwrap_or_else(|| u.clone()),
            })),
            "assignee_can_edit": assignee_can_edit,
            "auto_shifted": shifted,
            "triggered_rules": triggered_rules,
        })),
    )
        .into_response()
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
    pub done: Option<String>,
    pub bucket: Option<String>,
    pub cursor: Option<usize>,
}

/// Lists the caller's tasks bucketed by Seoul due date (`overdue`, `today`, `this_week`, `later`, `no_due`).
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

    let show_done = if let Some(ref d) = query.done {
        match d.trim() {
            "0" => false,
            "1" => true,
            _ => return bad_req("done 파라미터는 0 또는 1이어야 합니다"),
        }
    } else {
        query.show_done.as_deref() == Some("1")
    };
    if let Some(ref b) = query.bucket {
        if !matches!(
            b.as_str(),
            "overdue" | "today" | "this_week" | "later" | "no_due"
        ) {
            return bad_req("bucket 파라미터가 올바르지 않습니다");
        }
    }
    if let Some(c) = query.cursor {
        if query.bucket.is_none() || c > 10000 {
            return bad_req("cursor 파라미터가 올바르지 않습니다");
        }
    }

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
                p.work_item_type, p.approval_state, p.completed_at, \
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
    community_search_pages_where(&mut qb, &session.user, &perms);
    qb.push(" ORDER BY p.due_date ASC NULLS LAST, p.updated_at DESC LIMIT 500");

    let rows = match qb.build_query_as::<PageRow>().fetch_all(pool).await {
        Ok(r) => r,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let row_ids: Vec<i64> = rows.iter().map(|r| r.id).collect();
    let row_uuids: Vec<Uuid> = rows.iter().map(|r| r.public_id).collect();
    let task_dates = crate::db_props::community_task_dates(pool, &row_uuids)
        .await
        .unwrap_or_default();

    // 댓글 수 · 하위 작업 수 · 마지막 배정자 · 개인 섹션 배치 일괄 조회
    #[derive(sqlx::FromRow)]
    struct MetaCounts {
        page_id: i64,
        comments_n: i64,
        sub_done: i64,
        sub_total: i64,
        section_public_id: Option<Uuid>,
        assigned_by_username: Option<String>,
        assigned_by_display: Option<String>,
        proj_page_id: Option<i64>,
        proj_color: Option<String>,
    }
    let meta_rows = if row_ids.is_empty() {
        Vec::new()
    } else {
        sqlx::query_as::<_, MetaCounts>(
            "SELECT p.id AS page_id, \
                    (SELECT count(*) FROM community.comments c \
                      WHERE c.page_id = p.id AND c.deleted_at IS NULL AND c.hidden_at IS NULL) AS comments_n, \
                    (SELECT count(*) FROM community.pages ch \
                      WHERE ch.parent_page_id = p.id AND ch.deleted_at IS NULL \
                        AND COALESCE(ch.status, '') = 'done') AS sub_done, \
                    (SELECT count(*) FROM community.pages ch \
                      WHERE ch.parent_page_id = p.id AND ch.deleted_at IS NULL \
                        AND (ch.status IS NOT NULL OR ch.due_date IS NOT NULL OR ch.start_date IS NOT NULL)) AS sub_total, \
                    uts.public_id AS section_public_id, \
                    ab.username AS assigned_by_username, \
                    ab.display_name AS assigned_by_display, \
                    d.page_id AS proj_page_id, \
                    d.color AS proj_color \
               FROM community.pages p \
               LEFT JOIN community.user_task_placements utp \
                      ON utp.page_id = p.id AND utp.user_id = $2 \
               LEFT JOIN community.user_task_sections uts \
                      ON uts.id = utp.section_id \
               LEFT JOIN community.databases d ON d.id = p.database_id \
               LEFT JOIN LATERAL ( \
                   SELECT u.username, u.display_name \
                     FROM community.page_property_events e \
                     JOIN public.users u ON u.id = e.by_user_id \
                    WHERE e.page_id = p.id AND e.prop = 'assignee' \
                    ORDER BY e.at DESC LIMIT 1 \
               ) ab ON true \
              WHERE p.id = ANY($1)",
        )
        .bind(&row_ids)
        .bind(session.user.id)
        .fetch_all(pool)
        .await
        .unwrap_or_default()
    };

    let meta_map: HashMap<i64, MetaCounts> =
        meta_rows.into_iter().map(|m| (m.page_id, m)).collect();

    let proj_page_ids: Vec<i64> = meta_map
        .values()
        .filter_map(|m| m.proj_page_id)
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    let readable_proj_ids: HashSet<i64> = if proj_page_ids.is_empty() {
        HashSet::new()
    } else {
        crate::shared_sql::community_page_rows_nodoc(pool, &proj_page_ids, &session.user)
            .await
            .unwrap_or_default()
            .into_iter()
            .filter(|pr| {
                let (ok, code) = community_authz::decide_page_read(&session.user, pr);
                ok && code != "admin_all" && code != "board_moderator"
            })
            .map(|pr| pr.id)
            .collect()
    };

    // Seoul (+09:00) today date
    let seoul_today = (Utc::now() + Duration::hours(9)).date_naive();
    let days_until_sunday = (7 - seoul_today.weekday().number_from_monday() as i64).max(0);
    let week_end = seoul_today + Duration::days(days_until_sunday);

    let bucket_defs: &[(&str, &str)] = &[
        ("overdue", "기한 지남"),
        ("today", "오늘"),
        ("this_week", "이번 주"),
        ("later", "나중"),
        ("no_due", "날짜 없음"),
    ];
    let mut bucket_items: HashMap<&'static str, Vec<Value>> = HashMap::from([
        ("overdue", Vec::new()),
        ("today", Vec::new()),
        ("this_week", Vec::new()),
        ("later", Vec::new()),
        ("no_due", Vec::new()),
    ]);

    for r in rows {
        let bucket_key = match r.due_date {
            None => "no_due",
            Some(d) if d < seoul_today => "overdue",
            Some(d) if d == seoul_today => "today",
            Some(d) if d <= week_end => "this_week",
            Some(_) => "later",
        };
        let meta = meta_map.get(&r.id);
        let td = task_dates.get(&r.public_id);
        let proj_obj = if let (Some(ppid), Some(pub_pid), Some(ptitle)) = (
            meta.and_then(|m| m.proj_page_id),
            r.db_row_page_public_id,
            r.db_row_title.as_ref(),
        ) {
            if readable_proj_ids.contains(&ppid) {
                Some(json!({
                    "public_id": pub_pid,
                    "title": ptitle,
                    "color": community_project_color(ppid, meta.and_then(|m| m.proj_color.as_deref())),
                }))
            } else {
                None
            }
        } else {
            None
        };
        let assigned_by = meta
            .and_then(|m| m.assigned_by_username.as_ref().map(|u| (u, m.assigned_by_display.as_ref())))
            .or_else(|| {
                if r.author_id != Some(session.user.id) {
                    r.author_username
                        .as_ref()
                        .map(|u| (u, r.author_display_name.as_ref()))
                } else {
                    None
                }
            })
            .map(|(u, d)| {
                json!({
                    "username": u,
                    "display_name": d.cloned().unwrap_or_else(|| u.clone()),
                })
            });

        let doc_space = match r.space_kind.as_str() {
            "team" => json!({ "kind": "team", "name": r.space_name }),
            "personal" => json!({ "kind": "personal", "name": r.space_name }),
            _ => json!({ "kind": r.space_kind, "name": r.space_name }),
        };

        let item = json!({
            "id": r.public_id,
            "public_id": r.public_id,
            "title": r.title,
            "icon": r.icon,
            "status": r.status,
            "due": r.due_date,
            "due_date": r.due_date,
            "start": r.start_date,
            "start_date": r.start_date,
            "started": td.and_then(|t| t.started.clone()),
            "finished": td.and_then(|t| t.finished.clone()),
            "work_item_type": r.work_item_type,
            "approval_state": r.approval_state,
            "completed_at": r.completed_at,
            "section_id": meta.and_then(|m| m.section_public_id),
            "space_id": r.space_id,
            "space_name": r.space_name,
            "doc_space": doc_space,
            "project": proj_obj,
            "project_id": r.db_row_page_public_id,
            "project_title": r.db_row_title,
            "project_purpose": r.db_row_purpose,
            "assigned_by": assigned_by,
            "comments_n": meta.map(|m| m.comments_n).unwrap_or(0),
            "sub_done": meta.map(|m| m.sub_done).unwrap_or(0),
            "sub_total": meta.map(|m| m.sub_total).unwrap_or(0),
            "can_edit": community_authz::decide_page_change(&session.user, &r).0,
            "updated_at": r.updated_at,
        });
        bucket_items.get_mut(bucket_key).unwrap().push(item);
    }

    let page_size = 50usize;
    let cursor = query.cursor.unwrap_or(0);
    let mut out_buckets: Vec<Value> = Vec::new();
    for (bkey, bname) in bucket_defs {
        if let Some(ref filter_b) = query.bucket {
            if filter_b != bkey {
                continue;
            }
        }
        let all = bucket_items.remove(bkey).unwrap_or_default();
        let total_len = all.len();
        let start_idx = if query.bucket.is_some() {
            cursor.min(total_len)
        } else {
            0
        };
        let end_idx = (start_idx + page_size).min(total_len);
        let slice = all[start_idx..end_idx].to_vec();
        let next_cursor = if end_idx < total_len { Some(end_idx) } else { None };
        out_buckets.push(json!({
            "key": bkey,
            "name": bname,
            "items": slice,
            "next_cursor": next_cursor,
        }));
    }

    (
        StatusCode::OK,
        Json(json!({
            "today": seoul_today,
            "buckets": out_buckets,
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

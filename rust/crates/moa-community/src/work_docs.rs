use axum::extract::{Extension, Path as AxumPath, Query, State};
use axum::http::{HeaderMap, Method, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::{Postgres, QueryBuilder};
use uuid::Uuid;

use moa_core::search_text::{index_text, like_pattern, query_terms, tsquery};
use moa_core::RequestContext;
use moa_db::models::UserRow;

use crate::context::{
    audit_community, bad_req, clean_opt_text, json_err, parse_uuid_str, require_community,
    CommunityState,
};
use crate::save_doc::{community_save_doc, SaveDocInput, SaveDocOptions};
use crate::shared_sql::{
    community_authz, community_breadcrumb, community_mask_anon_page, community_next_position,
    community_page_depth, community_page_is_anon, community_page_row, community_page_row_nodoc,
    community_page_tags, community_rewrite_derived, community_space_row,
    community_visible_pages_where, community_work_projects, doc, ensure_personal_space,
    load_user_permissions, push_share_rank_join, effective_share_viewer_id, PageRow,
};
use crate::shell_views::{build_doc_render_ctx, render_doc_markdown};

/// Query parameters for `GET /api/work/documents`.
#[derive(Debug, Deserialize)]
pub struct WorkDocListQuery {
    pub space_id: Option<i64>,
    pub q: Option<String>,
    pub limit: Option<i64>,
}

/// Request payload for `POST /api/work/documents`.
#[derive(Debug, Deserialize)]
pub struct WorkDocCreateBody {
    pub title: Option<String>,
    pub doc: Option<Value>,
    pub markdown: Option<String>,
    pub space_id: Option<i64>,
    pub parent_id: Option<String>,
    pub visibility: Option<String>,
    pub status: Option<String>,
    pub icon: Option<String>,
}

/// Request payload for `PATCH /api/work/documents/{id}`.
#[derive(Debug, Deserialize)]
pub struct WorkDocPatchBody {
    pub title: Option<String>,
    pub doc: Option<Value>,
    pub markdown: Option<String>,
    pub doc_version: Option<i32>,
    pub summary: Option<String>,
    pub force_snapshot: Option<bool>,
}

/// Converts Markdown lines into a schema=1 block document (`DocMarkdown::fromMarkdown` parity).
pub fn markdown_to_doc(md: &str) -> Value {
    crate::doc_markdown::markdown_to_doc(md)
}

/// Formats a `PageRow` into the canonical `WorkDocuments` API JSON shape.
pub fn format_work_doc_summary(row: &PageRow, viewer: &UserRow) -> Value {
    let (can_edit, _) = community_authz::decide_page_change(viewer, row);
    let (can_manage, _) = community_authz::decide_page_manage(viewer, row);
    let excerpt: String = row.plain_text.chars().take(doc::MAX_EXCERPT_CHARS).collect();
    json!({
        "id": row.public_id,
        "space_id": row.space_id,
        "space_name": row.space_name,
        "space_kind": row.space_kind,
        "title": row.title,
        "icon": row.icon,
        "visibility": row.visibility,
        "status": row.status,
        "page_kind": row.page_kind,
        "doc_version": row.doc_version,
        "block_count": row.block_count,
        "excerpt": excerpt,
        "can_edit": can_edit,
        "can_manage": can_manage,
        "created_at": row.created_at,
        "updated_at": row.updated_at,
    })
}

/// Lists readable work projects (`GET /api/work/projects`).
pub async fn work_projects_list(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.read",
        "GET /api/work/projects",
        false,
        false,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let perms = match load_user_permissions(state.db.pool(), &session.user.role).await {
        Ok(p) => p,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    match community_work_projects(state.db.pool(), &session.user, &perms).await {
        Ok(projects) => (StatusCode::OK, Json(json!({ "projects": projects }))).into_response(),
        Err(_) => json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    }
}

/// Lists readable work documents (`GET /api/work/documents`).
pub async fn work_documents_list(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Query(query): Query<WorkDocListQuery>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.read",
        "GET /api/work/documents",
        false,
        false,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let limit = query.limit.unwrap_or(50).clamp(1, 100);
    let perms = match load_user_permissions(state.db.pool(), &session.user.role).await {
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
    qb.push_bind(effective_share_viewer_id(&session.user));
    push_share_rank_join(&mut qb, effective_share_viewer_id(&session.user));
    qb.push(" WHERE p.deleted_at IS NULL AND p.database_id IS NULL AND ");
    community_visible_pages_where(&mut qb, &session.user, &perms);

    if let Some(sid) = query.space_id {
        qb.push(" AND p.space_id = ");
        qb.push_bind(sid);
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

    qb.push(" ORDER BY p.updated_at DESC, p.id DESC LIMIT ");
    qb.push_bind(limit);

    let rows = match qb.build_query_as::<PageRow>().fetch_all(state.db.pool()).await {
        Ok(r) => r,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let items: Vec<Value> = rows
        .into_iter()
        .map(|mut r| {
            if community_page_is_anon(&r) {
                community_mask_anon_page(&mut r, &session.user);
            }
            format_work_doc_summary(&r, &session.user)
        })
        .collect();

    (StatusCode::OK, Json(json!({ "documents": items }))).into_response()
}

/// Creates a new work document (`POST /api/work/documents`).
pub async fn work_document_create(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Json(body): Json<WorkDocCreateBody>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.write",
        "POST /api/work/documents",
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
        let Some(pid_uuid) = parse_uuid_str(pid_raw) else {
            return bad_req("parent_id 형식이 올바르지 않습니다");
        };
        let p = match community_page_row_nodoc(pool, pid_uuid, &session.user).await {
            Ok(Some(r)) => r,
            Ok(None) => return json_err(StatusCode::NOT_FOUND, "상위 문서를 찾을 수 없습니다"),
            Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
        };
        if p.space_id != space.id || p.database_id.is_some() {
            return bad_req("같은 공간의 일반 문서 아래에만 만들 수 있습니다");
        }
        let (pok, preason) = community_authz::decide_page_change(&session.user, &p);
        if !pok {
            return json_err(StatusCode::FORBIDDEN, preason);
        }
        match community_page_depth(pool, Some(p.id)).await {
            Ok(d) if d >= 8 => return bad_req("하위 문서 깊이 한도(8단계)를 넘었습니다"),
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
            let requested = body.visibility.as_deref().unwrap_or("private");
            if !community_authz::is_valid_visibility(requested) {
                return bad_req("공개 범위가 올바르지 않습니다");
            }
            if let Some(par) = parent_row.as_ref() {
                let pvis = community_authz::base_visibility(par).unwrap_or("private");
                if !community_authz::fits_under_parent(requested, pvis) {
                    return bad_req("하위 문서는 상위 문서보다 넓게 공개할 수 없습니다");
                }
            }
            requested.to_string()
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
        Some(_) => return bad_req("아이콘 길이나 형식이 올바르지 않습니다"),
        None => None,
    };

    if let Some(st) = body.status.as_deref() {
        if !doc::is_valid_status(st) {
            return bad_req("상태 값이 올바르지 않습니다");
        }
    }

    let doc_val = if let Some(d) = body.doc {
        if let Err(code) = doc::validate_doc(&d) {
            return bad_req(code);
        }
        d
    } else if let Some(md) = body.markdown {
        let converted = markdown_to_doc(&md);
        if let Err(code) = doc::validate_doc(&converted) {
            return bad_req(code);
        }
        converted
    } else {
        doc::empty_doc()
    };

    let extracted = doc::extract_doc(&doc_val);
    let (tsv_input, _) = index_text(&[&title, &extracted.plain_text]);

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
    struct CreatedIds {
        id: i64,
        public_id: Uuid,
    }
    let created = match sqlx::query_as::<_, CreatedIds>(
        "INSERT INTO community.pages \
         (space_id, parent_page_id, position, title, icon, visibility, doc, doc_version, \
          plain_text, search_tsv, block_count, status, author_id, last_edited_by) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, 1, $8, to_tsvector('simple', $9), $10, $11, $12, $12) \
         RETURNING id, public_id",
    )
    .bind(space.id)
    .bind(parent_id)
    .bind(position)
    .bind(&title)
    .bind(&icon)
    .bind(&visibility)
    .bind(&doc_val)
    .bind(&extracted.plain_text)
    .bind(&tsv_input)
    .bind(extracted.block_count as i32)
    .bind(&body.status)
    .bind(session.user.id)
    .fetch_one(&mut *tx)
    .await
    {
        Ok(c) => c,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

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
        Some(&json!({ "public_id": created.public_id.to_string(), "via": "work_documents" })),
        "업무 문서 만들기",
    )
    .await;

    let row = match community_page_row(pool, created.public_id, &session.user).await {
        Ok(Some(r)) => r,
        _ => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };
    let mut payload = format_work_doc_summary(&row, &session.user);
    if let Some(obj) = payload.as_object_mut() {
        obj.insert("doc".to_string(), row.doc.clone().unwrap_or_else(doc::empty_doc));
    }
    (StatusCode::CREATED, Json(json!({ "document": payload }))).into_response()
}

/// Reads a single work document (`GET /api/work/documents/{id}`).
pub async fn work_document_get(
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
        "GET /api/work/documents/{id}",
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
        return json_err(StatusCode::NOT_FOUND, "문서를 찾을 수 없습니다");
    };
    let pool = state.db.pool();
    let mut row = match community_page_row(pool, public_id, &session.user).await {
        Ok(Some(r)) => r,
        Ok(None) => return json_err(StatusCode::NOT_FOUND, "문서를 찾을 수 없습니다"),
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };
    let (ok, reason) = community_authz::decide_page_read(&session.user, &row);
    if !ok {
        return json_err(StatusCode::NOT_FOUND, "문서를 찾을 수 없습니다");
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
            "관리 권한으로 문서 조회",
        )
        .await;
    }
    if community_page_is_anon(&row) {
        community_mask_anon_page(&mut row, &session.user);
    }
    let perms = match load_user_permissions(pool, &session.user.role).await {
        Ok(p) => p,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };
    let render_ctx = match build_doc_render_ctx(&state, &row, &session.user, &perms, false).await {
        Ok(c) => c,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };
    let empty = doc::empty_doc();
    let doc_val = row.doc.as_ref().unwrap_or(&empty);
    let markdown = render_doc_markdown(&row.title, doc_val, &render_ctx);
    let tags = community_page_tags(pool, row.id).await.unwrap_or_default();
    let breadcrumbs = community_breadcrumb(pool, &row, &session.user)
        .await
        .unwrap_or_default();

    let mut payload = format_work_doc_summary(&row, &session.user);
    if let Some(obj) = payload.as_object_mut() {
        obj.insert("doc".to_string(), doc_val.clone());
        obj.insert("markdown".to_string(), json!(markdown));
        obj.insert("tags".to_string(), json!(tags));
        obj.insert("breadcrumbs".to_string(), json!(breadcrumbs));
    }
    (StatusCode::OK, Json(json!({ "document": payload }))).into_response()
}

/// Updates a single work document (`PATCH /api/work/documents/{id}`) via `community_save_doc`.
pub async fn work_document_patch(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(id_str): AxumPath<String>,
    Json(body): Json<WorkDocPatchBody>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.write",
        "PATCH /api/work/documents/{id}",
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
        return json_err(StatusCode::NOT_FOUND, "문서를 찾을 수 없습니다");
    };
    let pool = state.db.pool();
    let current = match community_page_row_nodoc(pool, public_id, &session.user).await {
        Ok(Some(r)) => r,
        Ok(None) => return json_err(StatusCode::NOT_FOUND, "문서를 찾을 수 없습니다"),
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let doc_payload = if let Some(d) = body.doc {
        Some(d)
    } else {
        body.markdown.as_deref().map(markdown_to_doc)
    };
    let doc_version = body.doc_version.unwrap_or(current.doc_version);

    let saved = match community_save_doc(
        pool,
        current.id,
        &session.user,
        SaveDocInput {
            title: body.title,
            doc: doc_payload,
            doc_version,
        },
        SaveDocOptions {
            force_snapshot: body.force_snapshot.unwrap_or(false),
            summary: body.summary,
        },
    )
    .await
    {
        Ok(r) => r,
        Err(e) => return e.into_response(),
    };

    audit_community(
        &state,
        &ctx,
        Some(&session.user),
        "page.update",
        Some("page"),
        Some(saved.id),
        Some(&saved.title),
        "allow",
        None,
        Some(&json!({
            "public_id": saved.public_id.to_string(),
            "doc_version": saved.doc_version,
            "squashed": saved.squashed,
            "granted_by": saved.granted_by,
        })),
        "업무 문서 수정",
    )
    .await;

    let updated = match community_page_row(pool, saved.public_id, &session.user).await {
        Ok(Some(r)) => r,
        _ => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };
    let mut payload = format_work_doc_summary(&updated, &session.user);
    if let Some(obj) = payload.as_object_mut() {
        obj.insert(
            "doc".to_string(),
            updated.doc.clone().unwrap_or_else(doc::empty_doc),
        );
    }
    (StatusCode::OK, Json(json!({ "document": payload }))).into_response()
}

/// Method dispatcher for `/api/work/documents/{id}` (`GET` / `PATCH`).
pub async fn work_document(
    method: Method,
    state: State<CommunityState>,
    ctx: Extension<RequestContext>,
    headers: HeaderMap,
    path: AxumPath<String>,
    body: Option<Json<WorkDocPatchBody>>,
) -> Response {
    match method {
        Method::GET => work_document_get(state, ctx, headers, path).await,
        Method::PATCH => {
            let Some(Json(payload)) = body else {
                return bad_req("요청 본문이 필요합니다");
            };
            work_document_patch(state, ctx, headers, path, Json(payload)).await
        }
        _ => json_err(StatusCode::METHOD_NOT_ALLOWED, "허용되지 않은 메서드입니다"),
    }
}

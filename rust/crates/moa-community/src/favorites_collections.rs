use std::collections::{HashMap, HashSet};

use axum::extract::{Extension, Path as AxumPath, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::{Postgres, QueryBuilder, Transaction};
use uuid::Uuid;

use moa_core::authz::{can_community_write, PermissionSpec};
use moa_core::RequestContext;
use moa_db::models::UserRow;

use crate::authz::{self, AuthUser};
use crate::context::{
    bad_req, json_err, parse_pos_num, parse_uuid_str, require_community, CommunityState,
};
use crate::shared_sql::{
    community_authz, community_page_row_nodoc, community_search_pages_where,
    community_visible_pages_where, effective_share_viewer_id, load_user_permissions,
    push_share_rank_join,
};

pub const COMMUNITY_FAVORITES_MAX: i64 = 200;
pub const COMMUNITY_RECENT_MAX: i64 = 50;

fn collection_bad_req(reason: &str) -> Response {
    (
        StatusCode::BAD_REQUEST,
        Json(json!({
            "error": "모음의 이름·깊이·개수 한도를 확인해 주세요",
            "reason": reason,
        })),
    )
        .into_response()
}

fn validate_collection_name(raw: Option<&str>) -> Result<String, Response> {
    let Some(s) = raw else {
        return Err(collection_bad_req("bad_name"));
    };
    if s.chars().any(char::is_control) {
        return Err(collection_bad_req("bad_name"));
    }
    let trimmed = s.trim();
    let len = trimmed.chars().count();
    if len == 0 || len > 50 {
        return Err(collection_bad_req("bad_name"));
    }
    Ok(trimmed.to_string())
}

#[derive(Debug, sqlx::FromRow)]
struct CollectionRow {
    id: i64,
    name: String,
    parent_id: Option<i64>,
    position: i32,
}

async fn lock_owner_and_collection(
    tx: &mut Transaction<'_, Postgres>,
    owner_id: i64,
    col_id: Option<i64>,
) -> Result<Option<CollectionRow>, Response> {
    if sqlx::query("SELECT id FROM public.users WHERE id = $1 FOR UPDATE")
        .bind(owner_id)
        .execute(&mut **tx)
        .await
        .is_err()
    {
        return Err(json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"));
    }

    let Some(id) = col_id else {
        return Ok(None);
    };

    let row = match sqlx::query_as::<_, CollectionRow>(
        "SELECT id, name, parent_id, position \
           FROM community.collections \
          WHERE id = $1 AND owner_user_id = $2 \
          FOR UPDATE",
    )
    .bind(id)
    .bind(owner_id)
    .fetch_optional(&mut **tx)
    .await
    {
        Ok(Some(r)) => r,
        Ok(None) => return Err(json_err(StatusCode::NOT_FOUND, authz::MSG_NOT_FOUND)),
        Err(_) => return Err(json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류")),
    };

    Ok(Some(row))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CollectionWriteBody {
    pub name: Option<String>,
    pub parent_id: Option<i64>,
    pub position: Option<i32>,
}

async fn save_collection(
    state: CommunityState,
    user: &UserRow,
    existing_id: Option<i64>,
    body: CollectionWriteBody,
) -> Response {
    let pool = state.db.pool();
    let mut tx = match pool.begin().await {
        Ok(t) => t,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let existing = match lock_owner_and_collection(&mut tx, user.id, existing_id).await {
        Ok(r) => r,
        Err(resp) => {
            let _ = tx.rollback().await;
            return resp;
        }
    };

    let name_src = body
        .name
        .as_deref()
        .or_else(|| existing.as_ref().map(|r| r.name.as_str()));
    let name = match validate_collection_name(name_src) {
        Ok(n) => n,
        Err(resp) => {
            let _ = tx.rollback().await;
            return resp;
        }
    };

    let parent = body.parent_id;
    let position = body.position.unwrap_or(0);
    if parent.is_some_and(|p| p < 1) || position.abs() > 100_000 {
        let _ = tx.rollback().await;
        return collection_bad_req("bad_value");
    }

    #[derive(sqlx::FromRow)]
    struct ColParentRow {
        id: i64,
        parent_id: Option<i64>,
    }
    let all = match sqlx::query_as::<_, ColParentRow>(
        "SELECT id, parent_id FROM community.collections WHERE owner_user_id = $1",
    )
    .bind(user.id)
    .fetch_all(&mut *tx)
    .await
    {
        Ok(r) => r,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    if existing_id.is_none() && all.len() >= 50 {
        let _ = tx.rollback().await;
        return collection_bad_req("collection_limit");
    }

    let mut parents: HashMap<i64, Option<i64>> =
        all.into_iter().map(|a| (a.id, a.parent_id)).collect();
    let test_id = existing_id.unwrap_or(0);
    parents.insert(test_id, parent);

    for &start in parents.keys() {
        let mut seen = HashSet::new();
        let mut node = Some(start);
        let mut depth = 0usize;
        while let Some(cur) = node {
            depth += 1;
            if !seen.insert(cur) || !parents.contains_key(&cur) || depth > 3 {
                let _ = tx.rollback().await;
                return collection_bad_req("collection_depth");
            }
            node = parents.get(&cur).copied().flatten();
        }
    }

    let final_id = if let Some(id) = existing_id {
        if sqlx::query(
            "UPDATE community.collections SET name = $1, parent_id = $2, position = $3 WHERE id = $4",
        )
        .bind(&name)
        .bind(parent)
        .bind(position)
        .bind(id)
        .execute(&mut *tx)
        .await
        .is_err()
        {
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
        }
        id
    } else {
        match sqlx::query_scalar::<_, i64>(
            "INSERT INTO community.collections (owner_user_id, name, parent_id, position) \
             VALUES ($1, $2, $3, $4) RETURNING id",
        )
        .bind(user.id)
        .bind(&name)
        .bind(parent)
        .bind(position)
        .fetch_one(&mut *tx)
        .await
        {
            Ok(id) => id,
            Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
        }
    };

    if tx.commit().await.is_err() {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    (StatusCode::OK, Json(json!({ "ok": true, "id": final_id }))).into_response()
}

// ─────────────────────────────────────────────────────────────────────────────
// 1-7. collections_*
// ─────────────────────────────────────────────────────────────────────────────

/// Lists the current user's collections (`GET /api/collections`).
pub async fn collections_list(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.read",
        "GET /api/collections",
        false,
        false,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let rows = match sqlx::query_as::<_, CollectionRow>(
        "SELECT id, name, parent_id, position \
           FROM community.collections \
          WHERE owner_user_id = $1 \
          ORDER BY position, id",
    )
    .bind(session.user.id)
    .fetch_all(state.db.pool())
    .await
    {
        Ok(r) => r,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let cols: Vec<Value> = rows
        .into_iter()
        .map(|c| {
            json!({
                "id": c.id,
                "name": c.name,
                "parent_id": c.parent_id,
                "position": c.position,
            })
        })
        .collect();

    (StatusCode::OK, Json(json!({ "collections": cols }))).into_response()
}

/// Creates a new personal collection (`POST /api/collections`).
pub async fn collections_create(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Json(body): Json<CollectionWriteBody>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.read",
        "POST /api/collections",
        false,
        true,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    save_collection(state, &session.user, None, body).await
}

/// Returns a collection and its currently readable pages (`GET /api/collections/{num}`).
pub async fn collections_get(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(num_str): AxumPath<String>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.read",
        "GET /api/collections/{num}",
        false,
        false,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let Some(col_id) = parse_pos_num(&num_str) else {
        return json_err(StatusCode::NOT_FOUND, authz::MSG_NOT_FOUND);
    };

    let pool = state.db.pool();
    let perms = match load_user_permissions(pool, &session.user.role).await {
        Ok(p) => p,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let mut tx = match pool.begin().await {
        Ok(t) => t,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let Some(col) = (match lock_owner_and_collection(&mut tx, session.user.id, Some(col_id)).await
    {
        Ok(r) => r,
        Err(resp) => {
            let _ = tx.rollback().await;
            return resp;
        }
    }) else {
        let _ = tx.rollback().await;
        return json_err(StatusCode::NOT_FOUND, authz::MSG_NOT_FOUND);
    };

    #[derive(sqlx::FromRow)]
    struct ItemRow {
        id: Uuid,
        title: String,
        position: i32,
    }

    let mut qb: QueryBuilder<'_, Postgres> = QueryBuilder::new(
        "SELECT p.public_id AS id, p.title, ci.position \
           FROM community.collection_items ci \
           JOIN community.pages p ON p.id = ci.page_id \
           JOIN community.spaces s ON s.id = p.space_id \
           LEFT JOIN public.users owner ON owner.id = s.owner_user_id \
           LEFT JOIN community.spaces pb ON pb.id = p.published_board_id ",
    );
    push_share_rank_join(&mut qb, effective_share_viewer_id(&session.user));
    qb.push(" WHERE ci.collection_id = ");
    qb.push_bind(col_id);
    qb.push(" AND p.deleted_at IS NULL AND ");
    community_visible_pages_where(&mut qb, &session.user, &perms);
    qb.push(" ORDER BY ci.position, p.id");

    let items = match qb.build_query_as::<ItemRow>().fetch_all(&mut *tx).await {
        Ok(r) => r,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    if tx.commit().await.is_err() {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    let items_json: Vec<Value> = items
        .into_iter()
        .map(|it| {
            json!({
                "id": it.id.to_string(),
                "title": it.title,
                "position": it.position,
            })
        })
        .collect();

    (
        StatusCode::OK,
        Json(json!({
            "collection": { "id": col.id, "name": col.name },
            "items": items_json,
        })),
    )
        .into_response()
}

/// Updates a collection's name, parent, or position (`PATCH /api/collections/{num}`).
pub async fn collections_patch(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(num_str): AxumPath<String>,
    Json(body): Json<CollectionWriteBody>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.read",
        "PATCH /api/collections/{num}",
        false,
        true,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let Some(col_id) = parse_pos_num(&num_str) else {
        return json_err(StatusCode::NOT_FOUND, authz::MSG_NOT_FOUND);
    };

    save_collection(state, &session.user, Some(col_id), body).await
}

/// Deletes a collection owned by the current user (`DELETE /api/collections/{num}`).
pub async fn collections_delete(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(num_str): AxumPath<String>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.read",
        "DELETE /api/collections/{num}",
        false,
        true,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let Some(col_id) = parse_pos_num(&num_str) else {
        return json_err(StatusCode::NOT_FOUND, authz::MSG_NOT_FOUND);
    };

    let pool = state.db.pool();
    let mut tx = match pool.begin().await {
        Ok(t) => t,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    if let Err(resp) = lock_owner_and_collection(&mut tx, session.user.id, Some(col_id)).await {
        let _ = tx.rollback().await;
        return resp;
    }

    if sqlx::query("DELETE FROM community.collections WHERE id = $1 AND owner_user_id = $2")
        .bind(col_id)
        .bind(session.user.id)
        .execute(&mut *tx)
        .await
        .is_err()
    {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    if tx.commit().await.is_err() {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    (StatusCode::OK, Json(json!({ "ok": true, "id": col_id }))).into_response()
}

/// Adds a readable page to a collection (`PUT /api/collections/{num}/items/{id}`).
pub async fn collection_item_put(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath((num_str, page_id_str)): AxumPath<(String, String)>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.read",
        "PUT /api/collections/{num}/items/{id}",
        false,
        true,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let (Some(col_id), Some(page_uuid)) = (parse_pos_num(&num_str), parse_uuid_str(&page_id_str))
    else {
        return json_err(StatusCode::NOT_FOUND, authz::MSG_NOT_FOUND);
    };

    let pool = state.db.pool();
    let mut tx = match pool.begin().await {
        Ok(t) => t,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    if let Err(resp) = lock_owner_and_collection(&mut tx, session.user.id, Some(col_id)).await {
        let _ = tx.rollback().await;
        return resp;
    }

    let page = match community_page_row_nodoc(pool, page_uuid, &session.user).await {
        Ok(Some(p)) if community_authz::decide_page_read(&session.user, &p).0 => p,
        Ok(_) => {
            let _ = tx.rollback().await;
            return json_err(StatusCode::NOT_FOUND, authz::MSG_NOT_FOUND);
        }
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let count: i64 = match sqlx::query_scalar(
        "SELECT count(*)::bigint FROM community.collection_items WHERE collection_id = $1",
    )
    .bind(col_id)
    .fetch_one(&mut *tx)
    .await
    {
        Ok(n) => n,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let has: bool = match sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM community.collection_items WHERE collection_id = $1 AND page_id = $2)",
    )
    .bind(col_id)
    .bind(page.id)
    .fetch_one(&mut *tx)
    .await
    {
        Ok(h) => h,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    if !has && count >= 500 {
        let _ = tx.rollback().await;
        return collection_bad_req("collection_limit");
    }

    if sqlx::query(
        "INSERT INTO community.collection_items (collection_id, page_id, position) \
         VALUES ($1, $2, $3) ON CONFLICT DO NOTHING",
    )
    .bind(col_id)
    .bind(page.id)
    .bind(count as i32)
    .execute(&mut *tx)
    .await
    .is_err()
    {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    if tx.commit().await.is_err() {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    (StatusCode::OK, Json(json!({ "ok": true, "id": col_id }))).into_response()
}

/// Removes a page from a collection (`DELETE /api/collections/{num}/items/{id}`).
pub async fn collection_item_delete(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath((num_str, page_id_str)): AxumPath<(String, String)>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.read",
        "DELETE /api/collections/{num}/items/{id}",
        false,
        true,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let (Some(col_id), Some(page_uuid)) = (parse_pos_num(&num_str), parse_uuid_str(&page_id_str))
    else {
        return json_err(StatusCode::NOT_FOUND, authz::MSG_NOT_FOUND);
    };

    let pool = state.db.pool();
    let mut tx = match pool.begin().await {
        Ok(t) => t,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    if let Err(resp) = lock_owner_and_collection(&mut tx, session.user.id, Some(col_id)).await {
        let _ = tx.rollback().await;
        return resp;
    }

    let page = match community_page_row_nodoc(pool, page_uuid, &session.user).await {
        Ok(Some(p)) if community_authz::decide_page_read(&session.user, &p).0 => p,
        Ok(_) => {
            let _ = tx.rollback().await;
            return json_err(StatusCode::NOT_FOUND, authz::MSG_NOT_FOUND);
        }
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    if sqlx::query(
        "DELETE FROM community.collection_items WHERE collection_id = $1 AND page_id = $2",
    )
    .bind(col_id)
    .bind(page.id)
    .execute(&mut *tx)
    .await
    .is_err()
    {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    if tx.commit().await.is_err() {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    (StatusCode::OK, Json(json!({ "ok": true, "id": col_id }))).into_response()
}

// ─────────────────────────────────────────────────────────────────────────────
// 8-11. favorites_*
// ─────────────────────────────────────────────────────────────────────────────

fn can_delete_page_meta(
    auth_u: &AuthUser,
    role: &str,
    space_kind: &str,
    author_id: Option<i64>,
    space_owner_user_id: Option<i64>,
    space_team_id: Option<i64>,
    space_is_active: bool,
) -> bool {
    if !can_community_write(role) {
        return false;
    }
    let row = authz::PageRow {
        space_kind: space_kind.to_string(),
        author_id,
        space_owner_user_id,
        space_team_id,
        space_is_active,
        ..Default::default()
    };
    authz::decide_page_manage(auth_u, &row).0
}

/// Lists the current user's currently visible favorite pages (`GET /api/me/favorites`).
pub async fn favorites_list(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.read",
        "GET /api/me/favorites",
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

    #[derive(sqlx::FromRow)]
    struct FavRow {
        public_id: Uuid,
        title: String,
        icon: Option<String>,
        space_kind: String,
        space_name: String,
        author_id: Option<i64>,
        space_owner_user_id: Option<i64>,
        space_team_id: Option<i64>,
        space_is_active: bool,
    }

    let mut qb: QueryBuilder<'_, Postgres> = QueryBuilder::new(
        "SELECT p.public_id, p.title, p.icon, s.kind AS space_kind, s.name AS space_name, \
                p.author_id, s.owner_user_id AS space_owner_user_id, s.team_id AS space_team_id, \
                s.is_active AS space_is_active \
           FROM community.page_favorites f \
           JOIN community.pages p ON p.id = f.page_id \
           JOIN community.spaces s ON s.id = p.space_id \
           LEFT JOIN public.users owner ON owner.id = s.owner_user_id \
           LEFT JOIN community.spaces pb ON pb.id = p.published_board_id ",
    );
    push_share_rank_join(&mut qb, effective_share_viewer_id(&session.user));
    qb.push(" WHERE f.user_id = ");
    qb.push_bind(session.user.id);
    qb.push(" AND p.deleted_at IS NULL AND NOT (s.kind = 'board' AND p.hidden_at IS NOT NULL) AND ");
    community_search_pages_where(&mut qb, &session.user, &perms);
    qb.push(" ORDER BY f.position ASC, f.created_at ASC, p.id ASC LIMIT 200");

    let rows = match qb.build_query_as::<FavRow>().fetch_all(pool).await {
        Ok(r) => r,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let auth_u = AuthUser::from(&session.user);
    let pages: Vec<Value> = rows
        .into_iter()
        .map(|r| {
            let can_del = can_delete_page_meta(
                &auth_u,
                &session.user.role,
                &r.space_kind,
                r.author_id,
                r.space_owner_user_id,
                r.space_team_id,
                r.space_is_active,
            );
            json!({
                "id": r.public_id.to_string(),
                "title": r.title,
                "icon": r.icon,
                "space": { "kind": r.space_kind, "name": r.space_name },
                "can_delete": can_del,
            })
        })
        .collect();

    (
        StatusCode::OK,
        Json(json!({ "pages": pages, "limit": COMMUNITY_FAVORITES_MAX })),
    )
        .into_response()
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FavoritesReorderBody {
    pub ids: Vec<String>,
}

/// Reorders the current user's favorite pages (`PATCH /api/me/favorites`).
pub async fn favorites_reorder(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Json(body): Json<FavoritesReorderBody>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.read",
        "PATCH /api/me/favorites",
        false,
        true,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    if body.ids.len() > COMMUNITY_FAVORITES_MAX as usize {
        return bad_req("요청이 올바르지 않습니다");
    }

    let mut clean: Vec<Uuid> = Vec::with_capacity(body.ids.len());
    let mut seen: HashSet<Uuid> = HashSet::with_capacity(body.ids.len());
    for raw in &body.ids {
        let Some(u) = parse_uuid_str(raw) else {
            return bad_req("요청이 올바르지 않습니다");
        };
        if !seen.insert(u) {
            return bad_req("요청이 올바르지 않습니다");
        }
        clean.push(u);
    }

    if !clean.is_empty() {
        // Only updates `position` (matching tbox_app `UPDATE (position)` grant on page_favorites).
        if sqlx::query(
            "UPDATE community.page_favorites f \
                SET position = x.ord::int \
               FROM (SELECT p.id, t.ord \
                       FROM unnest($1::uuid[]) WITH ORDINALITY AS t(pid, ord) \
                       JOIN community.pages p ON p.public_id = t.pid) x \
              WHERE f.user_id = $2 \
                AND f.page_id = x.id",
        )
        .bind(&clean)
        .bind(session.user.id)
        .execute(state.db.pool())
        .await
        .is_err()
        {
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
        }
    }

    (StatusCode::OK, Json(json!({ "ok": true }))).into_response()
}

fn push_prune_invisible_favorites_sql<'a>(
    qb: &mut QueryBuilder<'a, Postgres>,
    user: &'a UserRow,
    perms: &'a [PermissionSpec],
) {
    qb.push(
        "DELETE FROM community.page_favorites f \
          WHERE f.user_id = ",
    );
    qb.push_bind(user.id);
    qb.push(
        " AND NOT EXISTS ( \
            SELECT 1 FROM community.pages p \
              JOIN community.spaces s ON s.id = p.space_id \
              LEFT JOIN public.users owner ON owner.id = s.owner_user_id \
              LEFT JOIN community.spaces pb ON pb.id = p.published_board_id ",
    );
    push_share_rank_join(qb, effective_share_viewer_id(user));
    qb.push(
        " WHERE p.id = f.page_id \
            AND p.deleted_at IS NULL \
            AND NOT (s.kind = 'board' AND p.hidden_at IS NOT NULL) \
            AND ",
    );
    community_search_pages_where(qb, user, perms);
    qb.push(")");
}

/// Adds a readable page to the current user's favorites (`PUT /api/pages/{id}/favorite`).
pub async fn favorite_put(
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
        "PUT /api/pages/{id}/favorite",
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
        return json_err(StatusCode::NOT_FOUND, authz::MSG_NOT_FOUND);
    };

    let pool = state.db.pool();
    let row = match community_page_row_nodoc(pool, public_id, &session.user).await {
        Ok(Some(r)) if community_authz::decide_page_read(&session.user, &r).0 => r,
        Ok(_) => return json_err(StatusCode::NOT_FOUND, authz::MSG_NOT_FOUND),
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };
    let page_id = row.id;

    let perms = match load_user_permissions(pool, &session.user.role).await {
        Ok(p) => p,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let mut tx = match pool.begin().await {
        Ok(t) => t,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let lock_key = (session.user.id % 2_147_483_647) as i32;
    if sqlx::query("SELECT pg_advisory_xact_lock(hashtext('community.page_favorites'), $1)")
        .bind(lock_key)
        .execute(&mut *tx)
        .await
        .is_err()
    {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    let have: bool = match sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM community.page_favorites WHERE user_id = $1 AND page_id = $2)",
    )
    .bind(session.user.id)
    .bind(page_id)
    .fetch_one(&mut *tx)
    .await
    {
        Ok(b) => b,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    if !have {
        #[derive(sqlx::FromRow)]
        struct StatRow {
            n: i64,
            last_pos: i32,
        }
        let mut stat = match sqlx::query_as::<_, StatRow>(
            "SELECT count(*)::bigint AS n, COALESCE(max(position), 0)::int AS last_pos \
               FROM community.page_favorites WHERE user_id = $1",
        )
        .bind(session.user.id)
        .fetch_one(&mut *tx)
        .await
        {
            Ok(s) => s,
            Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
        };

        if stat.n >= COMMUNITY_FAVORITES_MAX && !session.acting {
            let mut prune_qb: QueryBuilder<'_, Postgres> = QueryBuilder::new("");
            push_prune_invisible_favorites_sql(&mut prune_qb, &session.user, &perms);
            if prune_qb.build().execute(&mut *tx).await.is_err() {
                return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
            }
            stat = match sqlx::query_as::<_, StatRow>(
                "SELECT count(*)::bigint AS n, COALESCE(max(position), 0)::int AS last_pos \
                   FROM community.page_favorites WHERE user_id = $1",
            )
            .bind(session.user.id)
            .fetch_one(&mut *tx)
            .await
            {
                Ok(s) => s,
                Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
            };
        }

        if stat.n >= COMMUNITY_FAVORITES_MAX {
            let _ = tx.rollback().await;
            return json_err(
                StatusCode::CONFLICT,
                "즐겨찾기는 200개까지입니다 — 쓰지 않는 것을 먼저 빼 주세요",
            );
        }

        let next_pos = (stat.last_pos + 1).min(100_000);
        // Explicit column list matching `GRANT INSERT (user_id, page_id, position)`.
        if sqlx::query(
            "INSERT INTO community.page_favorites (user_id, page_id, position) \
             VALUES ($1, $2, $3) ON CONFLICT DO NOTHING",
        )
        .bind(session.user.id)
        .bind(page_id)
        .bind(next_pos)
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

    let mut lqb: QueryBuilder<'_, Postgres> = QueryBuilder::new(
        "SELECT 1 FROM community.pages p \
           JOIN community.spaces s ON s.id = p.space_id \
           LEFT JOIN public.users owner ON owner.id = s.owner_user_id \
           LEFT JOIN community.spaces pb ON pb.id = p.published_board_id ",
    );
    push_share_rank_join(&mut lqb, effective_share_viewer_id(&session.user));
    lqb.push(" WHERE p.id = ");
    lqb.push_bind(page_id);
    lqb.push(" AND p.deleted_at IS NULL AND NOT (s.kind = 'board' AND p.hidden_at IS NOT NULL) AND ");
    community_search_pages_where(&mut lqb, &session.user, &perms);
    let listed = lqb
        .build_query_scalar::<i32>()
        .fetch_optional(pool)
        .await
        .ok()
        .flatten()
        .is_some();

    (
        StatusCode::OK,
        Json(json!({ "ok": true, "favorite": true, "listed": listed })),
    )
        .into_response()
}

/// Removes a page from the current user's favorites (`DELETE /api/pages/{id}/favorite`).
pub async fn favorite_delete(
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
        "DELETE /api/pages/{id}/favorite",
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
        return json_err(StatusCode::NOT_FOUND, authz::MSG_NOT_FOUND);
    };

    if sqlx::query(
        "DELETE FROM community.page_favorites f \
          USING community.pages p \
          WHERE p.id = f.page_id \
            AND p.public_id = $1 \
            AND f.user_id = $2",
    )
    .bind(public_id)
    .bind(session.user.id)
    .execute(state.db.pool())
    .await
    .is_err()
    {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    (
        StatusCode::OK,
        Json(json!({ "ok": true, "favorite": false })),
    )
        .into_response()
}

// ─────────────────────────────────────────────────────────────────────────────
// 12-13. recent_list & recent_clear
// ─────────────────────────────────────────────────────────────────────────────

/// Lists the current user's recently viewed visible pages (`GET /api/me/recent`).
pub async fn recent_list(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.read",
        "GET /api/me/recent",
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

    #[derive(sqlx::FromRow)]
    struct RecentRow {
        public_id: Uuid,
        title: String,
        icon: Option<String>,
        space_kind: String,
        space_name: String,
        last_viewed_at: DateTime<Utc>,
        author_id: Option<i64>,
        space_owner_user_id: Option<i64>,
        space_team_id: Option<i64>,
        space_is_active: bool,
    }

    let mut qb: QueryBuilder<'_, Postgres> = QueryBuilder::new(
        "SELECT p.public_id, p.title, p.icon, s.kind AS space_kind, s.name AS space_name, \
                r.last_viewed_at, p.author_id, s.owner_user_id AS space_owner_user_id, \
                s.team_id AS space_team_id, s.is_active AS space_is_active \
           FROM community.page_recent r \
           JOIN community.pages p ON p.id = r.page_id \
           JOIN community.spaces s ON s.id = p.space_id \
           LEFT JOIN public.users owner ON owner.id = s.owner_user_id \
           LEFT JOIN community.spaces pb ON pb.id = p.published_board_id ",
    );
    push_share_rank_join(&mut qb, effective_share_viewer_id(&session.user));
    qb.push(" WHERE r.user_id = ");
    qb.push_bind(session.user.id);
    qb.push(" AND p.deleted_at IS NULL AND NOT (s.kind = 'board' AND p.hidden_at IS NOT NULL) AND ");
    community_search_pages_where(&mut qb, &session.user, &perms);
    qb.push(" ORDER BY r.last_viewed_at DESC, p.id DESC LIMIT 50");

    let rows = match qb.build_query_as::<RecentRow>().fetch_all(pool).await {
        Ok(r) => r,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let auth_u = AuthUser::from(&session.user);
    let pages: Vec<Value> = rows
        .into_iter()
        .map(|r| {
            let can_del = can_delete_page_meta(
                &auth_u,
                &session.user.role,
                &r.space_kind,
                r.author_id,
                r.space_owner_user_id,
                r.space_team_id,
                r.space_is_active,
            );
            json!({
                "id": r.public_id.to_string(),
                "title": r.title,
                "icon": r.icon,
                "space": { "kind": r.space_kind, "name": r.space_name },
                "can_delete": can_del,
                "last_viewed_at": r.last_viewed_at,
            })
        })
        .collect();

    (
        StatusCode::OK,
        Json(json!({ "pages": pages, "limit": COMMUNITY_RECENT_MAX })),
    )
        .into_response()
}

/// Clears all entries in the current user's recent-pages list (`DELETE /api/me/recent`).
pub async fn recent_clear(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.read",
        "DELETE /api/me/recent",
        false,
        true,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    if sqlx::query("DELETE FROM community.page_recent WHERE user_id = $1")
        .bind(session.user.id)
        .execute(state.db.pool())
        .await
        .is_err()
    {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    (StatusCode::OK, Json(json!({ "ok": true }))).into_response()
}

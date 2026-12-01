use std::collections::HashSet;

use axum::extract::{Extension, Path as AxumPath, Query, State};
use axum::http::{HeaderMap, Method, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

use moa_core::authz::{can_admin, can_community_write, ROLE_ADMIN, ROLE_MANAGER};
use moa_core::RequestContext;
use moa_db::models::UserRow;

use crate::authz::{self, AuthUser, GroupRow};
use crate::context::{
    audit_community, bad_req, is_valid_username_param, json_err, parse_uuid_str, require_community,
    CommunityState,
};
use crate::shared_sql::{
    community_authz, community_insert_property_event, community_next_position, community_page_row,
    community_page_row_nodoc, community_page_row_sql, effective_share_viewer_id,
    load_user_permissions, PageRow, SpaceRow,
};

fn target_title(title: &str) -> String {
    title.chars().take(30).collect()
}

fn to_authz_page(row: &PageRow) -> authz::PageRow {
    authz::PageRow {
        id: row.id,
        space_id: row.space_id,
        space_kind: row.space_kind.clone(),
        space_owner_user_id: row.space_owner_user_id,
        space_team_id: row.space_team_id,
        space_owner_team_id: row.owner_team_id,
        space_access_level: Some(row.space_access_level.clone()),
        space_is_active: row.space_is_active,
        space_board_kind: row.space_board_kind.clone().unwrap_or_default(),
        space_area: row.space_area.clone(),
        author_id: row.author_id,
        visibility: row.visibility.clone(),
        published_from: row.published_from.clone(),
        published_at: row.published_at,
        published_board_id: row.published_board_id,
        pub_kind: row.pub_kind.clone(),
        pub_access_level: row.pub_access_level.clone(),
        pub_team_id: row.pub_team_id,
        pub_is_active: row.pub_is_active.unwrap_or(false),
        pub_board_kind: row.pub_board_kind.clone(),
        pub_area: row.pub_area.clone(),
        deleted_at: row.deleted_at,
        hidden_at: row.hidden_at,
        purged_at: row.purged_at,
        share_level: row.share_level.clone(),
        share_user_id: row.share_user_id,
        database_id: row.database_id,
        dbself_public_id: row.db_self_public_id.map(|u| u.to_string()),
        dbself_purpose: row.db_self_purpose.clone(),
        form_view_id: row.form_view_id.clone(),
        form_direct_share: row.form_direct_share,
        web_publish_allowed: row.web_publish_allowed,
        ai_excluded: false,
        ai_allowed_version: row.ai_allowed_version.map(|v| v as i64),
        doc_version: row.doc_version as i64,
        ..Default::default()
    }
}

struct ShareGate {
    row: PageRow,
    may_change: bool,
}

async fn run_share_gate(
    state: &CommunityState,
    ctx: &RequestContext,
    actor: &UserRow,
    public_id: Uuid,
) -> Result<ShareGate, Response> {
    let pool = state.db.pool();
    let row = match community_page_row(pool, public_id, actor).await {
        Ok(Some(r)) => r,
        Ok(None) => return Err(json_err(StatusCode::NOT_FOUND, authz::MSG_NOT_FOUND)),
        Err(_) => return Err(json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류")),
    };
    let page_title = target_title(&row.title);
    let (may_read, read_code) = community_authz::decide_page_read(actor, &row);
    if !may_read {
        if read_code == authz::CODE_NOT_FOUND {
            return Err(json_err(StatusCode::NOT_FOUND, authz::MSG_NOT_FOUND));
        }
        if read_code == authz::CODE_NOT_OWNER {
            let det = json!({ "page_title": page_title });
            audit_community(
                state,
                ctx,
                Some(actor),
                "page.read",
                Some("page"),
                Some(row.id),
                Some(&page_title),
                "deny",
                Some(authz::CODE_NOT_OWNER),
                Some(&det),
                "페이지 읽기 거부",
            )
            .await;
        } else {
            tracing::warn!(request_id = %ctx.request_id, code = read_code, "community page.read deny (shares)");
        }
        return Err(json_err(StatusCode::FORBIDDEN, authz::MSG_FORBIDDEN));
    }

    if read_code == authz::CODE_ADMIN_ALL
        || read_code == authz::CODE_SAME_TEAM
        || (read_code == authz::CODE_BOARD_MODERATOR && row.space_kind == "personal")
    {
        let det = json!({ "granted_by": read_code, "page_title": page_title });
        audit_community(
            state,
            ctx,
            Some(actor),
            "page.read",
            Some("page"),
            Some(row.id),
            Some(&page_title),
            "allow",
            Some(read_code),
            Some(&det),
            "페이지 읽기 허용",
        )
        .await;
    }

    let (may_change, _) = community_authz::decide_page_change(actor, &row);
    Ok(ShareGate { row, may_change })
}

fn ensure_empty_json_body(body: Option<Json<Value>>) -> Result<(), Response> {
    match body {
        None => Ok(()),
        Some(Json(Value::Object(map))) if map.is_empty() => Ok(()),
        Some(Json(Value::Array(arr))) if arr.is_empty() => Ok(()),
        _ => Err(bad_req("요청 본문이 올바르지 않습니다")),
    }
}

fn escape_ilike_hash(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '#' | '%' | '_' => {
                out.push('#');
                out.push(ch);
            }
            _ => out.push(ch),
        }
    }
    out
}

fn validate_group_name(raw: &str) -> Result<String, Response> {
    if raw.chars().any(char::is_control) {
        return Err(bad_req("요청이 올바르지 않습니다"));
    }
    let trimmed = raw.trim();
    let len = trimmed.chars().count();
    if len == 0 || len > 50 {
        return Err(bad_req("요청이 올바르지 않습니다"));
    }
    Ok(trimmed.to_string())
}

fn is_unique_violation(err: &sqlx::Error) -> bool {
    matches!(
        err,
        sqlx::Error::Database(db_err) if db_err.code().as_deref() == Some("23505")
    )
}

#[derive(Debug, sqlx::FromRow)]
struct FullGroupRow {
    id: i64,
    public_id: Uuid,
    name: String,
    created_by: i64,
    manager_team_id: Option<i64>,
    deleted_at: Option<DateTime<Utc>>,
    is_member: bool,
}

impl FullGroupRow {
    fn to_authz(&self) -> GroupRow {
        GroupRow {
            id: self.id,
            created_by: self.created_by,
            manager_team_id: self.manager_team_id,
            deleted_at: self.deleted_at,
            is_member: self.is_member,
        }
    }
}

async fn load_group_row<'e, E>(
    ex: E,
    public_id: Uuid,
    viewer_id: i64,
    for_update: bool,
) -> Result<Option<FullGroupRow>, sqlx::Error>
where
    E: sqlx::Executor<'e, Database = Postgres>,
{
    let lock = if for_update { " FOR UPDATE OF g" } else { "" };
    let sql = format!(
        "SELECT g.id, g.public_id, g.name, g.created_by, g.manager_team_id, g.deleted_at, \
                EXISTS(SELECT 1 FROM community.share_group_members m \
                        WHERE m.group_id = g.id AND m.user_id = $1) AS is_member \
           FROM community.share_groups g \
          WHERE g.public_id = $2{lock}"
    );
    sqlx::query_as::<_, FullGroupRow>(&sql)
        .bind(viewer_id)
        .bind(public_id)
        .fetch_optional(ex)
        .await
}

async fn format_group_out<'e, E>(
    ex: E,
    g: &FullGroupRow,
    auth_u: &AuthUser,
) -> Result<Value, sqlx::Error>
where
    E: sqlx::Executor<'e, Database = Postgres>,
{
    #[derive(sqlx::FromRow)]
    struct MemberRow {
        username: String,
        display_name: Option<String>,
    }
    let members = sqlx::query_as::<_, MemberRow>(
        "SELECT u.username, u.display_name \
           FROM community.share_group_members m \
           JOIN public.users u ON u.id = m.user_id \
          WHERE m.group_id = $1 \
          ORDER BY u.username",
    )
    .bind(g.id)
    .fetch_all(ex)
    .await?;

    let member_count = members.len();
    let members_json: Vec<Value> = members
        .into_iter()
        .map(|m| json!({ "username": m.username, "display_name": m.display_name }))
        .collect();
    let can_manage = authz::decide_group_manage(auth_u, &g.to_authz());

    Ok(json!({
        "id": g.public_id.to_string(),
        "name": g.name,
        "members": members_json,
        "member_count": member_count,
        "can_manage": can_manage,
    }))
}

// ─────────────────────────────────────────────────────────────────────────────
// 1. pages_shares_list (GET /api/pages/{id}/shares)
// ─────────────────────────────────────────────────────────────────────────────

/// Lists direct and inherited user/group shares on a page (`GET /api/pages/{id}/shares`).
pub async fn pages_shares_list(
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
        "GET /api/pages/{id}/shares",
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
        return json_err(StatusCode::NOT_FOUND, authz::MSG_NOT_FOUND);
    };
    let gate = match run_share_gate(&state, &ctx, &session.user, public_id).await {
        Ok(g) => g,
        Err(resp) => return resp,
    };
    let row = gate.row;
    let pool = state.db.pool();
    let auth_u = AuthUser::from(&session.user);
    let auth_row = to_authz_page(&row);

    let (may_manage, _) = authz::decide_page_share(&auth_u, &auth_row);
    let may_names = gate.may_change && can_community_write(&session.user.role);

    #[derive(sqlx::FromRow)]
    struct InheritedShareRow {
        username: String,
        display_name: Option<String>,
        role: String,
        is_active: bool,
        level: String,
        granted_by_name: Option<String>,
        granted_by_display_name: Option<String>,
        created_at: DateTime<Utc>,
        lvl: i32,
        from_id: Uuid,
        from_title: String,
    }

    let share_rows = match sqlx::query_as::<_, InheritedShareRow>(
        r#"
        WITH RECURSIVE up(id, parent_page_id, space_id, lvl) AS (
            SELECT a.id, a.parent_page_id, a.space_id, 0
              FROM community.pages a WHERE a.id = $1
            UNION ALL
            SELECT b.id, b.parent_page_id, b.space_id, up.lvl + 1
              FROM community.pages b JOIN up ON b.id = up.parent_page_id
             WHERE b.space_id = up.space_id AND b.deleted_at IS NULL AND up.lvl < 16
        )
        SELECT u.username, u.display_name, u.role, u.is_active, sh.level,
               gb.username AS granted_by_name,
               gb.display_name AS granted_by_display_name,
               sh.created_at, up.lvl, src.public_id AS from_id, src.title AS from_title
          FROM up
          JOIN community.page_shares sh ON sh.page_id = up.id
          JOIN public.users u ON u.id = sh.user_id
          JOIN community.pages src ON src.id = up.id
          LEFT JOIN public.users gb ON gb.id = sh.granted_by
         ORDER BY up.lvl ASC, u.username ASC
         LIMIT 500
        "#,
    )
    .bind(row.id)
    .fetch_all(pool)
    .await
    {
        Ok(r) => r,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let mut my_level: Option<String> = None;
    let mut all_shares = Vec::with_capacity(share_rows.len());
    for r in share_rows {
        let inherited = r.lvl > 0;
        if !inherited && r.username == session.user.username && my_level.is_none() {
            my_level = Some(r.level.clone());
        }
        all_shares.push(json!({
            "username": r.username,
            "display_name": r.display_name,
            "role": r.role,
            "is_active": r.is_active,
            "level": r.level,
            "granted_by": r.granted_by_name,
            "granted_by_display_name": r.granted_by_display_name,
            "created_at": r.created_at,
            "inherited": inherited,
            "from_id": if inherited { Some(r.from_id.to_string()) } else { None },
            "from_title": if inherited { Some(r.from_title) } else { None },
        }));
    }

    #[derive(sqlx::FromRow)]
    struct GroupShareRow {
        id: i64,
        public_id: Uuid,
        name: String,
        created_by: i64,
        manager_team_id: Option<i64>,
        deleted_at: Option<DateTime<Utc>>,
        level: String,
        page_id: i64,
        is_member: bool,
        member_count: i64,
    }

    let group_rows = match sqlx::query_as::<_, GroupShareRow>(
        r#"
        WITH RECURSIVE chain AS (
            SELECT id, parent_page_id, space_id, 1 AS depth FROM community.pages WHERE id = $1
            UNION ALL
            SELECT p.id, p.parent_page_id, p.space_id, c.depth + 1
              FROM community.pages p JOIN chain c ON p.id = c.parent_page_id
             WHERE p.space_id = c.space_id AND p.deleted_at IS NULL AND c.depth < 16
        )
        SELECT g.id, g.public_id, g.name, g.created_by, g.manager_team_id, g.deleted_at,
               sh.level, sh.page_id,
               EXISTS(SELECT 1 FROM community.share_group_members m
                       WHERE m.group_id = g.id AND m.user_id = $2) AS is_member,
               (SELECT count(*)::bigint FROM community.share_group_members m
                 WHERE m.group_id = g.id) AS member_count
          FROM chain c
          JOIN community.page_shares sh ON sh.page_id = c.id
          JOIN community.share_groups g ON g.id = sh.group_id
         WHERE g.deleted_at IS NULL
        "#,
    )
    .bind(row.id)
    .bind(session.user.id)
    .fetch_all(pool)
    .await
    {
        Ok(r) => r,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let groups: Vec<Value> = group_rows
        .into_iter()
        .map(|g| {
            let gr = GroupRow {
                id: g.id,
                created_by: g.created_by,
                manager_team_id: g.manager_team_id,
                deleted_at: g.deleted_at,
                is_member: g.is_member,
            };
            let can = authz::decide_group_read(&auth_u, &gr);
            json!({
                "id": if can { Some(g.public_id.to_string()) } else { None },
                "name": if can { Some(g.name) } else { None },
                "member_count": g.member_count,
                "level": g.level,
                "inherited": g.page_id != row.id,
            })
        })
        .collect();

    let count = all_shares.len();
    let shares_val = if may_names {
        Value::Array(all_shares)
    } else {
        Value::Null
    };
    let share_level = authz::share_level_for(&auth_u, &auth_row);

    (
        StatusCode::OK,
        Json(json!({
            "page": {
                "id": row.public_id.to_string(),
                "title": row.title,
            },
            "groups": groups,
            "count": count,
            "shares": shares_val,
            "my_level": my_level,
            "share_level": share_level,
            "can_manage": may_manage && can_community_write(&session.user.role),
            "me": session.user.username,
        })),
    )
        .into_response()
}

// ─────────────────────────────────────────────────────────────────────────────
// 2. pages_share_put (PUT /api/pages/{id}/shares/{username})
// ─────────────────────────────────────────────────────────────────────────────

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SharePutBody {
    pub level: String,
}

/// Grants or updates a direct user share on a page (`PUT /api/pages/{id}/shares/{username}`).
pub async fn pages_share_put(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath((id_str, username)): AxumPath<(String, String)>,
    Json(body): Json<SharePutBody>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.write",
        "PUT /api/pages/{id}/shares/{username}",
        false,
        true,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    if !is_valid_username_param(&username) {
        return json_err(StatusCode::NOT_FOUND, authz::MSG_NOT_FOUND);
    }
    if !authz::SHARE_LEVELS.contains(&body.level.as_str()) {
        return bad_req("요청이 올바르지 않습니다");
    }

    let Some(public_id) = parse_uuid_str(&id_str) else {
        return json_err(StatusCode::NOT_FOUND, authz::MSG_NOT_FOUND);
    };
    let gate = match run_share_gate(&state, &ctx, &session.user, public_id).await {
        Ok(g) => g,
        Err(resp) => return resp,
    };
    let row = gate.row;
    let page_id = row.id;
    let page_title = target_title(&row.title);
    let auth_u = AuthUser::from(&session.user);
    let auth_row = to_authz_page(&row);

    let (may_manage, manage_code) = authz::decide_page_share(&auth_u, &auth_row);
    if !may_manage && manage_code == authz::CODE_SPACE_GOVERNED {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "게시판 글은 게시판 등급을 따릅니다", "reason": "space_governed" })),
        )
            .into_response();
    }
    if !may_manage {
        let det = json!({
            "page_title": page_title,
            "share_user": username,
            "share_level": body.level,
        });
        audit_community(
            &state,
            &ctx,
            Some(&session.user),
            "page.share",
            Some("page"),
            Some(page_id),
            Some(&page_title),
            "deny",
            Some(authz::CODE_NOT_OWNER),
            Some(&det),
            "페이지 공유 권한 거부",
        )
        .await;
        return json_err(StatusCode::FORBIDDEN, authz::MSG_FORBIDDEN);
    }

    let target = match state.db.find_user_by_username(&username).await {
        Ok(t) => t,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };
    let target_auth = target.as_ref().map(AuthUser::from);
    if !authz::decide_share_target(target_auth.as_ref(), &auth_row).0 {
        let det = json!({
            "page_title": page_title,
            "share_user": username,
            "share_level": body.level,
        });
        audit_community(
            &state,
            &ctx,
            Some(&session.user),
            "page.share",
            Some("page"),
            Some(page_id),
            Some(&page_title),
            "deny",
            Some(authz::CODE_TARGET_NOT_PERMITTED),
            Some(&det),
            "공유 대상 거부",
        )
        .await;
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": "그 사람에게는 공유할 수 없습니다",
                "reason": authz::CODE_TARGET_NOT_PERMITTED,
            })),
        )
            .into_response();
    }
    let Some(target_user) = target else {
        return json_err(StatusCode::BAD_REQUEST, "그 사람에게는 공유할 수 없습니다");
    };

    let pool = state.db.pool();
    let mut tx = match pool.begin().await {
        Ok(t) => t,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let prev: Option<String> = match sqlx::query_scalar(
        "SELECT level FROM community.page_shares \
          WHERE page_id = $1 AND user_id = $2 FOR UPDATE",
    )
    .bind(page_id)
    .bind(target_user.id)
    .fetch_optional(&mut *tx)
    .await
    {
        Ok(p) => p,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let changed = prev.as_deref() != Some(body.level.as_str());
    if changed {
        if sqlx::query(
            "INSERT INTO community.page_shares (page_id, user_id, level, granted_by) \
             VALUES ($1, $2, $3, $4) \
             ON CONFLICT (page_id, user_id) \
             DO UPDATE SET level = EXCLUDED.level, granted_by = EXCLUDED.granted_by",
        )
        .bind(page_id)
        .bind(target_user.id)
        .bind(&body.level)
        .bind(session.user.id)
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

    if changed {
        let det = json!({
            "granted_by": manage_code,
            "page_title": page_title,
            "share_user": target_user.username,
            "share_from": prev,
            "share_level": body.level,
        });
        audit_community(
            &state,
            &ctx,
            Some(&session.user),
            "page.share",
            Some("page"),
            Some(page_id),
            Some(&page_title),
            "allow",
            Some(manage_code),
            Some(&det),
            "페이지 공유 설정",
        )
        .await;
    }

    (
        StatusCode::OK,
        Json(json!({
            "share": {
                "username": target_user.username,
                "display_name": target_user.display_name,
                "role": target_user.role,
                "level": body.level,
            },
            "from": prev,
            "changed": changed,
        })),
    )
        .into_response()
}

// ─────────────────────────────────────────────────────────────────────────────
// 3. pages_share_delete (DELETE /api/pages/{id}/shares/{username})
// ─────────────────────────────────────────────────────────────────────────────

/// Revokes a direct user share on a page (`DELETE /api/pages/{id}/shares/{username}`).
/// Uses policy `community.read` so view-shared guests can remove their own share.
pub async fn pages_share_delete(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath((id_str, username)): AxumPath<(String, String)>,
    body: Option<Json<Value>>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.read",
        "DELETE /api/pages/{id}/shares/{username}",
        false,
        true,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    if let Err(resp) = ensure_empty_json_body(body) {
        return resp;
    }
    if !is_valid_username_param(&username) {
        return json_err(StatusCode::NOT_FOUND, authz::MSG_NOT_FOUND);
    }

    let Some(public_id) = parse_uuid_str(&id_str) else {
        return json_err(StatusCode::NOT_FOUND, authz::MSG_NOT_FOUND);
    };
    let gate = match run_share_gate(&state, &ctx, &session.user, public_id).await {
        Ok(g) => g,
        Err(resp) => return resp,
    };
    let row = gate.row;
    let page_id = row.id;
    let page_title = target_title(&row.title);
    let auth_u = AuthUser::from(&session.user);
    let auth_row = to_authz_page(&row);

    let is_self = username == session.user.username;
    let (may_manage, manage_code) = authz::decide_page_share(&auth_u, &auth_row);
    if !may_manage && !is_self {
        let det = json!({
            "page_title": page_title,
            "share_user": username,
        });
        audit_community(
            &state,
            &ctx,
            Some(&session.user),
            "page.share",
            Some("page"),
            Some(page_id),
            Some(&page_title),
            "deny",
            Some(authz::CODE_NOT_OWNER),
            Some(&det),
            "페이지 공유 해제 권한 거부",
        )
        .await;
        return json_err(StatusCode::FORBIDDEN, authz::MSG_FORBIDDEN);
    }
    let granted_by = if may_manage {
        manage_code
    } else {
        authz::CODE_SHARED
    };

    let Some(target) = (match state.db.find_user_by_username(&username).await {
        Ok(u) => u,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    }) else {
        return json_err(StatusCode::NOT_FOUND, authz::MSG_NOT_FOUND);
    };

    let pool = state.db.pool();
    let mut tx = match pool.begin().await {
        Ok(t) => t,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let gone_level: Option<String> = match sqlx::query_scalar(
        "DELETE FROM community.page_shares \
          WHERE page_id = $1 AND user_id = $2 \
         RETURNING level",
    )
    .bind(page_id)
    .bind(target.id)
    .fetch_optional(&mut *tx)
    .await
    {
        Ok(l) => l,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let Some(level) = gone_level else {
        let _ = tx.rollback().await;
        return json_err(StatusCode::NOT_FOUND, authz::MSG_NOT_FOUND);
    };

    if tx.commit().await.is_err() {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    let det = json!({
        "granted_by": granted_by,
        "page_title": page_title,
        "share_user": target.username,
        "share_from": level,
        "share_level": Value::Null,
    });
    audit_community(
        &state,
        &ctx,
        Some(&session.user),
        "page.share",
        Some("page"),
        Some(page_id),
        Some(&page_title),
        "allow",
        Some(granted_by),
        Some(&det),
        "페이지 공유 해제",
    )
    .await;

    (
        StatusCode::OK,
        Json(json!({
            "removed": {
                "username": target.username,
                "level": level,
            }
        })),
    )
        .into_response()
}

// ─────────────────────────────────────────────────────────────────────────────
// 4. pages_group_share (PUT/DELETE /api/pages/{id}/group-shares/{gid})
// ─────────────────────────────────────────────────────────────────────────────

/// Grants, updates, or removes a share group on a page (`PUT`/`DELETE /api/pages/{id}/group-shares/{gid}`).
pub async fn pages_group_share(
    method: Method,
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath((page_id_str, group_id_str)): AxumPath<(String, String)>,
    body: Option<Json<Value>>,
) -> Response {
    let route_pat = if method == Method::DELETE {
        "DELETE /api/pages/{id}/group-shares/{gid}"
    } else {
        "PUT /api/pages/{id}/group-shares/{gid}"
    };
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.write",
        route_pat,
        false,
        true,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let (Some(page_uuid), Some(group_uuid)) =
        (parse_uuid_str(&page_id_str), parse_uuid_str(&group_id_str))
    else {
        return json_err(StatusCode::NOT_FOUND, authz::MSG_NOT_FOUND);
    };

    let want_level = if method != Method::DELETE {
        let Some(Json(Value::Object(map))) = body else {
            return bad_req("요청이 올바르지 않습니다");
        };
        if map.len() != 1 || !map.contains_key("level") {
            return bad_req("요청이 올바르지 않습니다");
        }
        let Some(lvl) = map.get("level").and_then(Value::as_str) else {
            return bad_req("요청이 올바르지 않습니다");
        };
        if !authz::SHARE_LEVELS.contains(&lvl) {
            return bad_req("요청이 올바르지 않습니다");
        }
        Some(lvl.to_string())
    } else {
        None
    };

    let pool = state.db.pool();
    let mut tx = match pool.begin().await {
        Ok(t) => t,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    if sqlx::query("SELECT id FROM community.pages WHERE public_id = $1 FOR UPDATE")
        .bind(page_uuid)
        .fetch_optional(&mut *tx)
        .await
        .is_err()
    {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    let sql_page = format!(
        "{} WHERE p.public_id = $2 AND p.deleted_at IS NULL",
        community_page_row_sql(false)
    );
    let page = match sqlx::query_as::<_, PageRow>(&sql_page)
        .bind(effective_share_viewer_id(&session.user))
        .bind(page_uuid)
        .fetch_optional(&mut *tx)
        .await
    {
        Ok(Some(p)) => p,
        Ok(None) => {
            let _ = tx.rollback().await;
            return json_err(StatusCode::NOT_FOUND, authz::MSG_NOT_FOUND);
        }
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let auth_u = AuthUser::from(&session.user);
    let auth_row = to_authz_page(&page);
    if !authz::decide_page_share(&auth_u, &auth_row).0 {
        let _ = tx.rollback().await;
        return json_err(StatusCode::FORBIDDEN, authz::MSG_FORBIDDEN);
    }

    let group = match load_group_row(&mut *tx, group_uuid, session.user.id, true).await {
        Ok(Some(g)) if authz::decide_group_read(&auth_u, &g.to_authz()) => g,
        Ok(_) => {
            let _ = tx.rollback().await;
            return json_err(StatusCode::NOT_FOUND, authz::MSG_NOT_FOUND);
        }
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    if method == Method::DELETE {
        if sqlx::query("DELETE FROM community.page_shares WHERE page_id = $1 AND group_id = $2")
            .bind(page.id)
            .bind(group.id)
            .execute(&mut *tx)
            .await
            .is_err()
        {
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
        }
    } else if let Some(ref lvl) = want_level {
        if sqlx::query(
            "INSERT INTO community.page_shares (page_id, group_id, level, granted_by) \
             VALUES ($1, $2, $3, $4) \
             ON CONFLICT (page_id, group_id) \
             DO UPDATE SET level = EXCLUDED.level, granted_by = EXCLUDED.granted_by",
        )
        .bind(page.id)
        .bind(group.id)
        .bind(lvl)
        .bind(session.user.id)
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

    let page_title = target_title(&page.title);
    let det = json!({ "group_id": group.public_id.to_string() });
    audit_community(
        &state,
        &ctx,
        Some(&session.user),
        "page.share",
        Some("page"),
        Some(page.id),
        Some(&page_title),
        "allow",
        None,
        Some(&det),
        "그룹 공유 변경",
    )
    .await;

    (StatusCode::OK, Json(json!({ "ok": true }))).into_response()
}

// ─────────────────────────────────────────────────────────────────────────────
// 5. share_candidates (GET /api/share-candidates)
// ─────────────────────────────────────────────────────────────────────────────

#[derive(Debug, Deserialize)]
pub struct ShareCandidatesQuery {
    pub page: Option<String>,
    pub q: Option<String>,
    #[serde(rename = "for")]
    pub purpose: Option<String>,
}

/// Searches active user candidates for sharing or handover (`GET /api/share-candidates`).
pub async fn share_candidates(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Query(query): Query<ShareCandidatesQuery>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.read",
        "GET /api/share-candidates",
        false,
        false,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    const LIMIT: i64 = 20;

    let Some(page_uuid) = query
        .page
        .as_deref()
        .map(str::trim)
        .and_then(parse_uuid_str)
    else {
        return json_err(StatusCode::NOT_FOUND, authz::MSG_NOT_FOUND);
    };
    let purpose = if query.purpose.as_deref().map(str::trim) == Some("handover") {
        "handover"
    } else {
        "share"
    };

    let pool = state.db.pool();
    let row = match community_page_row_nodoc(pool, page_uuid, &session.user).await {
        Ok(Some(r)) => r,
        Ok(None) => return json_err(StatusCode::NOT_FOUND, authz::MSG_NOT_FOUND),
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let auth_u = AuthUser::from(&session.user);
    let auth_row = to_authz_page(&row);
    let (mut may, mut code) = if purpose == "handover" {
        authz::decide_page_handover(&auth_u, &auth_row)
    } else {
        authz::decide_page_share(&auth_u, &auth_row)
    };
    if may && !can_community_write(&session.user.role) {
        may = false;
        code = authz::CODE_ROLE_NOT_PERMITTED;
    }
    if !may {
        tracing::warn!(request_id = %ctx.request_id, purpose, code, "community share-candidates deny");
        return json_err(StatusCode::FORBIDDEN, authz::MSG_FORBIDDEN);
    }

    let q: String = query
        .q
        .as_deref()
        .unwrap_or("")
        .trim()
        .chars()
        .take(64)
        .collect();

    let candidates: Vec<Value> = if q.is_empty() {
        Vec::new()
    } else {
        let active_roles: Vec<String> = match sqlx::query_scalar::<_, String>(
            "SELECT DISTINCT role FROM public.users WHERE is_active = true ORDER BY role",
        )
        .fetch_all(pool)
        .await
        {
            Ok(rs) => rs
                .into_iter()
                .filter(|r| can_community_write(r))
                .collect(),
            Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
        };

        let like = format!("%{}%", escape_ilike_hash(&q));
        let write_only = purpose == "handover";

        #[derive(sqlx::FromRow)]
        struct CandRow {
            username: String,
            display_name: Option<String>,
            role: String,
        }

        let rows = match sqlx::query_as::<_, CandRow>(
            "SELECT u.username, u.display_name, u.role \
               FROM public.users u \
              WHERE u.is_active = true \
                AND (u.username ILIKE $1 ESCAPE '#' OR u.display_name ILIKE $1 ESCAPE '#') \
                AND u.id IS DISTINCT FROM $2 \
                AND (NOT $3 OR u.role = ANY($4)) \
              ORDER BY u.username \
              LIMIT $5",
        )
        .bind(&like)
        .bind(row.space_owner_user_id)
        .bind(write_only)
        .bind(&active_roles)
        .bind(LIMIT)
        .fetch_all(pool)
        .await
        {
            Ok(r) => r,
            Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
        };

        rows.into_iter()
            .map(|r| {
                json!({
                    "username": r.username,
                    "display_name": r.display_name,
                    "role": r.role,
                })
            })
            .collect()
    };

    let total = candidates.len();
    (
        StatusCode::OK,
        Json(json!({
            "page": { "id": row.public_id.to_string() },
            "for": purpose,
            "candidates": candidates,
            "total": total,
            "limit": LIMIT,
            "q": q,
        })),
    )
        .into_response()
}

// ─────────────────────────────────────────────────────────────────────────────
// 6. pages_handover (POST /api/pages/{id}/handover)
// ─────────────────────────────────────────────────────────────────────────────

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HandoverBody {
    pub to: String,
    pub keep: String,
}

async fn ensure_personal_space_in_tx(
    tx: &mut Transaction<'_, Postgres>,
    owner_id: i64,
    owner_username: &str,
    actor_id: i64,
) -> Result<(SpaceRow, bool), sqlx::Error> {
    if let Some(existing) = sqlx::query_as::<_, SpaceRow>(
        "SELECT id, kind, owner_user_id, team_id, name, description, access_level, \
                notice, board_kind, area, is_active, web_publish_allowed, post_count, \
                created_by, created_at, updated_at \
           FROM community.spaces WHERE kind = 'personal' AND owner_user_id = $1",
    )
    .bind(owner_id)
    .fetch_optional(&mut **tx)
    .await?
    {
        return Ok((existing, false));
    }
    let raw_name = format!("{owner_username}의 공간");
    let space_name: String = raw_name.chars().take(50).collect();

    let inserted = sqlx::query_as::<_, SpaceRow>(
        "INSERT INTO community.spaces (kind, owner_user_id, name, description, access_level, notice, created_by) \
         VALUES ('personal', $1, $2, '', 'private', false, $3) \
         ON CONFLICT DO NOTHING \
         RETURNING id, kind, owner_user_id, team_id, name, description, access_level, \
                   notice, board_kind, area, is_active, web_publish_allowed, post_count, \
                   created_by, created_at, updated_at",
    )
    .bind(owner_id)
    .bind(&space_name)
    .bind(actor_id)
    .fetch_optional(&mut **tx)
    .await?;

    if let Some(row) = inserted {
        return Ok((row, true));
    }

    let row = sqlx::query_as::<_, SpaceRow>(
        "SELECT id, kind, owner_user_id, team_id, name, description, access_level, \
                notice, board_kind, area, is_active, web_publish_allowed, post_count, \
                created_by, created_at, updated_at \
           FROM community.spaces WHERE kind = 'personal' AND owner_user_id = $1",
    )
    .bind(owner_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok((row, false))
}

async fn db_sync_row_handover(
    tx: &mut Transaction<'_, Postgres>,
    page_id: i64,
    by_user_id: i64,
) -> Result<(), sqlx::Error> {
    #[derive(sqlx::FromRow)]
    struct SyncRow {
        database_id: Option<i64>,
        properties: Option<Value>,
        want_db: Option<i64>,
    }
    let Some(r) = sqlx::query_as::<_, SyncRow>(
        "SELECT p.database_id, p.properties, d.id AS want_db \
           FROM community.pages p \
           LEFT JOIN community.databases d ON d.page_id = p.parent_page_id \
          WHERE p.id = $1",
    )
    .bind(page_id)
    .fetch_optional(&mut **tx)
    .await?
    else {
        return Ok(());
    };
    if r.database_id == r.want_db {
        return Ok(());
    }
    if let Some(old_db_id) = r.database_id {
        let old_schema: Option<Value> =
            sqlx::query_scalar("SELECT schema FROM community.databases WHERE id = $1")
                .bind(old_db_id)
                .fetch_optional(&mut **tx)
                .await?;
        if let (Some(Value::Array(cols)), Some(Value::Object(vals))) = (old_schema, r.properties) {
            for col in cols {
                if let Some(key) = col.get("key").and_then(Value::as_str) {
                    if let Some(v) = vals.get(key).filter(|v| !v.is_null()) {
                        let prop_name = format!("db:{key}");
                        let display = match v {
                            Value::String(s) => s.clone(),
                            other => other.to_string(),
                        };
                        let _ = community_insert_property_event(
                            &mut **tx,
                            page_id,
                            &prop_name,
                            Some(&display),
                            None,
                            by_user_id,
                        )
                        .await?;
                    }
                }
            }
        }
    }
    sqlx::query(
        "UPDATE community.pages \
            SET database_id = $1, \
                properties = CASE WHEN $1::bigint IS NULL THEN NULL ELSE '{}'::jsonb END \
          WHERE id = $2",
    )
    .bind(r.want_db)
    .bind(page_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Transfers ownership of a personal page and its live subtree to another user (`POST /api/pages/{id}/handover`).
pub async fn pages_handover(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(id_str): AxumPath<String>,
    Json(body): Json<HandoverBody>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.write",
        "POST /api/pages/{id}/handover",
        false,
        true,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    if !is_valid_username_param(&body.to)
        || !matches!(body.keep.as_str(), "none" | "view" | "edit")
    {
        return bad_req("요청이 올바르지 않습니다");
    }

    let Some(public_id) = parse_uuid_str(&id_str) else {
        return json_err(StatusCode::NOT_FOUND, authz::MSG_NOT_FOUND);
    };
    let pool = state.db.pool();
    let row = match community_page_row(pool, public_id, &session.user).await {
        Ok(Some(r)) => r,
        Ok(None) => return json_err(StatusCode::NOT_FOUND, authz::MSG_NOT_FOUND),
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let page_id = row.id;
    let page_title = target_title(&row.title);
    let from_id = row.space_owner_user_id.unwrap_or(0);
    let from_name = row.owner_username.clone().unwrap_or_default();
    let deny_detail = json!({
        "page_title": page_title,
        "to_user": body.to,
        "kept_level": body.keep,
    });

    let auth_u = AuthUser::from(&session);
    let auth_row = to_authz_page(&row);
    let (may, code) = authz::decide_page_handover(&auth_u, &auth_row);
    if !may {
        if code == authz::CODE_NOT_FOUND {
            return json_err(StatusCode::NOT_FOUND, authz::MSG_NOT_FOUND);
        }
        if code == authz::CODE_SPACE_GOVERNED {
            let is_board = row.space_kind == "board";
            let reason = if is_board {
                "board_post"
            } else {
                authz::CODE_SPACE_GOVERNED
            };
            audit_community(
                &state,
                &ctx,
                Some(&session.user),
                "page.handover",
                Some("page"),
                Some(page_id),
                Some(&page_title),
                "deny",
                Some(reason),
                Some(&deny_detail),
                "인계 불가 대상",
            )
            .await;
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({
                    "error": if is_board {
                        "게시판 글은 넘길 수 없습니다"
                    } else {
                        "팀 공간의 페이지는 팀이 주인이라 넘길 수 없습니다"
                    },
                    "reason": authz::CODE_SPACE_GOVERNED,
                })),
            )
                .into_response();
        }
        if code == authz::CODE_NOT_OWNER {
            audit_community(
                &state,
                &ctx,
                Some(&session.user),
                "page.handover",
                Some("page"),
                Some(page_id),
                Some(&page_title),
                "deny",
                Some(authz::CODE_NOT_OWNER),
                Some(&deny_detail),
                "페이지 인계 권한 거부",
            )
            .await;
        } else {
            tracing::warn!(request_id = %ctx.request_id, code, page_id, "community page.handover deny");
        }
        return json_err(StatusCode::FORBIDDEN, authz::MSG_FORBIDDEN);
    }

    if code == authz::CODE_ADMIN_ALL && !session.reauth_fresh {
        audit_community(
            &state,
            &ctx,
            Some(&session.user),
            "page.handover",
            Some("page"),
            Some(page_id),
            Some(&page_title),
            "deny",
            Some("reauth_required"),
            Some(&deny_detail),
            "관리자 인계 재인증 필요",
        )
        .await;
        return (
            StatusCode::FORBIDDEN,
            Json(json!({ "error": authz::MSG_REAUTH_REQUIRED, "next": "reauth" })),
        )
            .into_response();
    }

    let target = match state.db.find_user_by_username(&body.to).await {
        Ok(t) => t,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };
    let target_auth = target.as_ref().map(AuthUser::from);
    let mut target_ok = authz::decide_handover_target(target_auth.as_ref(), &auth_row).0;
    if target_ok && code == authz::CODE_TEAM_SCOPE {
        if let Some(ref tu) = target {
            if tu.id == session.user.id {
                target_ok = false;
            }
        }
    }
    let Some(target_user) = target.filter(|_| target_ok) else {
        audit_community(
            &state,
            &ctx,
            Some(&session.user),
            "page.handover",
            Some("page"),
            Some(page_id),
            Some(&page_title),
            "deny",
            Some(authz::CODE_TARGET_NOT_PERMITTED),
            Some(&deny_detail),
            "인계 대상 거부",
        )
        .await;
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": "그 사람에게는 넘길 수 없습니다 (활성 계정이고 글을 쓸 수 있는 역할이어야 합니다)",
                "reason": authz::CODE_TARGET_NOT_PERMITTED,
            })),
        )
            .into_response();
    };

    let live_ids: Vec<i64> = match sqlx::query_scalar(
        r#"
        WITH RECURSIVE down AS (
            SELECT p.id, 0 AS lvl FROM community.pages p
             WHERE p.id = $1 AND p.deleted_at IS NULL
            UNION ALL
            SELECT c.id, d.lvl + 1 FROM community.pages c
              JOIN down d ON c.parent_page_id = d.id
             WHERE c.deleted_at IS NULL AND d.lvl < 32
        )
        SELECT id FROM down ORDER BY lvl ASC, id ASC
        "#,
    )
    .bind(page_id)
    .fetch_all(pool)
    .await
    {
        Ok(ids) => ids,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    if live_ids.is_empty() {
        return json_err(StatusCode::NOT_FOUND, authz::MSG_NOT_FOUND);
    }

    let procedure_count: i64 = sqlx::query_scalar(
        r#"
        WITH RECURSIVE branch AS (
            SELECT id, page_kind FROM community.pages WHERE id = $1 AND deleted_at IS NULL
            UNION ALL
            SELECT p.id, p.page_kind FROM community.pages p
              JOIN branch b ON p.parent_page_id = b.id
             WHERE p.deleted_at IS NULL
        )
        SELECT count(*)::bigint FROM branch WHERE page_kind = 'procedure'
        "#,
    )
    .bind(page_id)
    .fetch_one(pool)
    .await
    .unwrap_or(0);

    let old_space_id = row.space_id;
    let old_parent_id = row.parent_page_id;
    let kept_level: Option<&str> = if body.keep == "none" {
        None
    } else {
        Some(body.keep.as_str())
    };

    let mut tx = match pool.begin().await {
        Ok(t) => t,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let (target_space, space_created) = match ensure_personal_space_in_tx(
        &mut tx,
        target_user.id,
        &target_user.username,
        session.user.id,
    )
    .await
    {
        Ok(res) => res,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };
    let new_space_id = target_space.id;

    let automation_count = match sqlx::query(
        "UPDATE community.automations a \
            SET owner_user_id = $1, is_enabled = false, last_dry_run_at = NULL, updated_at = now() \
          WHERE a.deleted_at IS NULL \
            AND (a.scope_page_id = ANY($2) OR EXISTS ( \
                SELECT 1 FROM jsonb_array_elements(a.actions) action \
                JOIN community.pages source ON source.public_id::text = action->'source'->>'page' \
                WHERE source.id = ANY($2)))",
    )
    .bind(target_user.id)
    .bind(&live_ids)
    .execute(&mut *tx)
    .await
    {
        Ok(r) => r.rows_affected() as i64,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let moved = match sqlx::query(
        "UPDATE community.pages \
            SET space_id = $1, updated_at = now() \
          WHERE id = ANY($2) AND deleted_at IS NULL",
    )
    .bind(new_space_id)
    .bind(&live_ids)
    .execute(&mut *tx)
    .await
    {
        Ok(r) => r.rows_affected() as i64,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };
    if moved < 1 {
        let _ = tx.rollback().await;
        return json_err(StatusCode::NOT_FOUND, authz::MSG_NOT_FOUND);
    }

    let next_pos = match community_next_position(&mut *tx, new_space_id, None).await {
        Ok(p) => p,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };
    if sqlx::query("UPDATE community.pages SET parent_page_id = NULL, position = $1 WHERE id = $2")
        .bind(next_pos)
        .bind(page_id)
        .execute(&mut *tx)
        .await
        .is_err()
    {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    if db_sync_row_handover(&mut tx, page_id, session.user.id)
        .await
        .is_err()
    {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    let old_siblings: Vec<i64> = match sqlx::query_scalar(
        "SELECT p.id FROM community.pages p \
          WHERE p.space_id = $1 AND p.deleted_at IS NULL \
            AND p.parent_page_id IS NOT DISTINCT FROM $2 \
          ORDER BY p.position, p.id LIMIT 2000",
    )
    .bind(old_space_id)
    .bind(old_parent_id)
    .fetch_all(&mut *tx)
    .await
    {
        Ok(s) => s,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    for (idx, sib_id) in old_siblings.into_iter().enumerate() {
        if sqlx::query("UPDATE community.pages SET position = $1 WHERE id = $2")
            .bind(idx as i32)
            .bind(sib_id)
            .execute(&mut *tx)
            .await
            .is_err()
        {
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
        }
    }

    if sqlx::query(
        "DELETE FROM community.page_shares WHERE user_id = $1 AND page_id = ANY($2)",
    )
    .bind(target_user.id)
    .bind(&live_ids)
    .execute(&mut *tx)
    .await
    .is_err()
    {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    if let Some(kept) = kept_level {
        if from_id > 0
            && sqlx::query(
                "INSERT INTO community.page_shares (page_id, user_id, level, granted_by) \
                 VALUES ($1, $2, $3, $4) \
                 ON CONFLICT (page_id, user_id) \
                 DO UPDATE SET level = EXCLUDED.level, granted_by = EXCLUDED.granted_by",
            )
            .bind(page_id)
            .bind(from_id)
            .bind(kept)
            .bind(session.user.id)
            .execute(&mut *tx)
            .await
            .is_err()
        {
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
        }
    }

    if sqlx::query(
        "INSERT INTO community.handovers \
            (root_page_id, from_user_id, to_user_id, by_user_id, page_count, kept_level) \
         VALUES ($1, $2, $3, $4, $5, $6)",
    )
    .bind(page_id)
    .bind(from_id)
    .bind(target_user.id)
    .bind(session.user.id)
    .bind(moved as i32)
    .bind(kept_level)
    .execute(&mut *tx)
    .await
    .is_err()
    {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    if tx.commit().await.is_err() {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    if space_created {
        let sdet = json!({
            "granted_by": code,
            "page_title": page_title,
            "to_user": target_user.username,
        });
        audit_community(
            &state,
            &ctx,
            Some(&session.user),
            "space.create",
            Some("space"),
            Some(new_space_id),
            Some(&target_space.name),
            "allow",
            Some("handover"),
            Some(&sdet),
            "인계 대상 개인 공간 생성",
        )
        .await;
    }

    let hdet = json!({
        "granted_by": code,
        "page_title": page_title,
        "from_user": from_name,
        "to_user": target_user.username,
        "page_count": moved,
        "procedure_count": procedure_count,
        "automations": automation_count,
        "kept_level": kept_level,
    });
    let reason_opt = if code == authz::CODE_OWNER {
        None
    } else {
        Some(code)
    };
    audit_community(
        &state,
        &ctx,
        Some(&session.user),
        "page.handover",
        Some("page"),
        Some(page_id),
        Some(&page_title),
        "allow",
        reason_opt,
        Some(&hdet),
        "페이지 인계",
    )
    .await;

    if target_user.id != session.user.id {
        if let Ok(Some(moved_row)) = community_page_row(pool, public_id, &target_user).await {
            let t_auth = AuthUser::from(&target_user);
            let moved_auth = to_authz_page(&moved_row);
            let perms = load_user_permissions(pool, &target_user.role)
                .await
                .unwrap_or_default();
            if authz::decide_mention_target(Some(&t_auth), &moved_auth, &perms).0 {
                let _ = sqlx::query(
                    "INSERT INTO community.notifications (user_id, kind, page_id, comment_id, actor_id) \
                     VALUES ($1, 'handover', $2, NULL, $3)",
                )
                .bind(target_user.id)
                .bind(moved_row.id)
                .bind(session.user.id)
                .execute(pool)
                .await;
            }
        }
    }

    (
        StatusCode::OK,
        Json(json!({
            "page": { "id": public_id.to_string(), "title": row.title },
            "from": from_name,
            "to": target_user.username,
            "to_display_name": target_user.display_name,
            "page_count": moved,
            "procedure_count": procedure_count,
            "automations": automation_count,
            "kept": kept_level,
        })),
    )
        .into_response()
}

// ─────────────────────────────────────────────────────────────────────────────
// 7-11. groups_* (GET/POST /api/groups, GET/PATCH/DELETE /api/groups/{id})
// ─────────────────────────────────────────────────────────────────────────────

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GroupCreateBody {
    pub name: String,
    pub members: Option<Vec<String>>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GroupPatchBody {
    pub name: Option<String>,
    pub members: Option<Vec<String>>,
}

fn is_manager_plus(role: &str) -> bool {
    role == ROLE_ADMIN || role == ROLE_MANAGER
}

async fn sync_group_members_in_tx(
    tx: &mut Transaction<'_, Postgres>,
    actor: &UserRow,
    group: &FullGroupRow,
    members: &[String],
    state: &CommunityState,
) -> Result<(Vec<i64>, Vec<i64>), Response> {
    if members.len() > 500 {
        return Err(bad_req("요청이 올바르지 않습니다"));
    }
    let actor_auth = AuthUser::from(actor);
    let group_auth = group.to_authz();
    let mut want: Vec<i64> = Vec::new();
    let mut seen: HashSet<i64> = HashSet::new();

    for name in members {
        let u = match state.db.find_user_by_username(name).await {
            Ok(Some(u)) => u,
            Ok(None) => {
                return Err(json_err(StatusCode::FORBIDDEN, authz::MSG_FORBIDDEN));
            }
            Err(_) => {
                return Err(json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"));
            }
        };
        let target_auth = AuthUser::from(&u);
        if !authz::decide_group_member(&actor_auth, &group_auth, &target_auth) {
            return Err(json_err(StatusCode::FORBIDDEN, authz::MSG_FORBIDDEN));
        }
        if seen.insert(u.id) {
            want.push(u.id);
        }
    }

    let old_ids: Vec<i64> = match sqlx::query_scalar(
        "SELECT user_id FROM community.share_group_members WHERE group_id = $1",
    )
    .bind(group.id)
    .fetch_all(&mut **tx)
    .await
    {
        Ok(ids) => ids,
        Err(_) => return Err(json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류")),
    };

    let want_set: HashSet<i64> = want.iter().copied().collect();
    let old_set: HashSet<i64> = old_ids.iter().copied().collect();

    let mut removed = Vec::new();
    for uid in old_ids {
        if !want_set.contains(&uid) {
            if sqlx::query(
                "DELETE FROM community.share_group_members WHERE group_id = $1 AND user_id = $2",
            )
            .bind(group.id)
            .bind(uid)
            .execute(&mut **tx)
            .await
            .is_err()
            {
                return Err(json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"));
            }
            if sqlx::query(
                "INSERT INTO community.group_member_events (group_id, user_id, action, by_user_id) \
                 VALUES ($1, $2, 'remove', $3)",
            )
            .bind(group.id)
            .bind(uid)
            .bind(actor.id)
            .execute(&mut **tx)
            .await
            .is_err()
            {
                return Err(json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"));
            }
            removed.push(uid);
        }
    }

    let mut added = Vec::new();
    for uid in want {
        if !old_set.contains(&uid) {
            if sqlx::query(
                "INSERT INTO community.share_group_members (group_id, user_id, added_by) \
                 VALUES ($1, $2, $3)",
            )
            .bind(group.id)
            .bind(uid)
            .bind(actor.id)
            .execute(&mut **tx)
            .await
            .is_err()
            {
                return Err(json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"));
            }
            if sqlx::query(
                "INSERT INTO community.group_member_events (group_id, user_id, action, by_user_id) \
                 VALUES ($1, $2, 'add', $3)",
            )
            .bind(group.id)
            .bind(uid)
            .bind(actor.id)
            .execute(&mut **tx)
            .await
            .is_err()
            {
                return Err(json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"));
            }
            added.push(uid);
        }
    }

    Ok((removed, added))
}

/// Lists share groups visible to the current user (`GET /api/groups`).
pub async fn groups_list(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.read",
        "GET /api/groups",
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
    let is_adm = can_admin(&session.user.role);
    let rows = match sqlx::query_as::<_, FullGroupRow>(
        "SELECT g.id, g.public_id, g.name, g.created_by, g.manager_team_id, g.deleted_at, \
                EXISTS(SELECT 1 FROM community.share_group_members m \
                        WHERE m.group_id = g.id AND m.user_id = $1) AS is_member \
           FROM community.share_groups g \
          WHERE g.deleted_at IS NULL \
            AND ($2 OR g.created_by = $1 \
                 OR EXISTS(SELECT 1 FROM community.share_group_members m \
                            WHERE m.group_id = g.id AND m.user_id = $1)) \
          ORDER BY lower(g.name)",
    )
    .bind(session.user.id)
    .bind(is_adm)
    .fetch_all(pool)
    .await
    {
        Ok(r) => r,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let auth_u = AuthUser::from(&session.user);
    let mut groups = Vec::with_capacity(rows.len());
    for g in &rows {
        match format_group_out(pool, g, &auth_u).await {
            Ok(v) => groups.push(v),
            Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
        }
    }

    (
        StatusCode::OK,
        Json(json!({
            "groups": groups,
            "can_create": is_manager_plus(&session.user.role),
        })),
    )
        .into_response()
}

/// Creates a share group (`POST /api/groups`).
pub async fn groups_create(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Json(body): Json<GroupCreateBody>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.write",
        "POST /api/groups",
        false,
        true,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    if !is_manager_plus(&session.user.role) {
        return json_err(StatusCode::FORBIDDEN, authz::MSG_FORBIDDEN);
    }

    let name = match validate_group_name(&body.name) {
        Ok(n) => n,
        Err(resp) => return resp,
    };
    let members = body.members.unwrap_or_default();
    let group_uuid = Uuid::new_v4();
    let is_adm = can_admin(&session.user.role);
    let kind = if is_adm { "admin" } else { "manager" };
    let manager_team_id = if is_adm { None } else { session.user.team_id };

    let pool = state.db.pool();
    let mut tx = match pool.begin().await {
        Ok(t) => t,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    if let Err(e) = sqlx::query(
        "INSERT INTO community.share_groups (public_id, name, created_by, kind, manager_team_id) \
         VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(group_uuid)
    .bind(&name)
    .bind(session.user.id)
    .bind(kind)
    .bind(manager_team_id)
    .execute(&mut *tx)
    .await
    {
        let _ = tx.rollback().await;
        if is_unique_violation(&e) {
            return bad_req("이미 쓰는 그룹 이름입니다");
        }
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    let group = match load_group_row(&mut *tx, group_uuid, session.user.id, true).await {
        Ok(Some(g)) => g,
        _ => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let (removed, added) =
        match sync_group_members_in_tx(&mut tx, &session.user, &group, &members, &state).await {
            Ok(res) => res,
            Err(resp) => {
                let _ = tx.rollback().await;
                return resp;
            }
        };

    if tx.commit().await.is_err() {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    audit_community(
        &state,
        &ctx,
        Some(&session.user),
        "group.create",
        Some("system"),
        Some(group.id),
        None,
        "allow",
        None,
        Some(&json!({})),
        "공유 그룹 생성",
    )
    .await;
    for _ in removed {
        audit_community(
            &state,
            &ctx,
            Some(&session.user),
            "group.member_remove",
            Some("system"),
            Some(group.id),
            None,
            "allow",
            None,
            Some(&json!({})),
            "공유 그룹 구성원 제거",
        )
        .await;
    }
    for _ in added {
        audit_community(
            &state,
            &ctx,
            Some(&session.user),
            "group.member_add",
            Some("system"),
            Some(group.id),
            None,
            "allow",
            None,
            Some(&json!({})),
            "공유 그룹 구성원 추가",
        )
        .await;
    }

    (
        StatusCode::OK,
        Json(json!({ "ok": true, "id": group_uuid.to_string() })),
    )
        .into_response()
}

/// Fetches a single share group and its members (`GET /api/groups/{id}`).
pub async fn groups_get(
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
        "GET /api/groups/{id}",
        false,
        false,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let Some(group_uuid) = parse_uuid_str(&id_str) else {
        return json_err(StatusCode::NOT_FOUND, authz::MSG_NOT_FOUND);
    };
    let pool = state.db.pool();
    let auth_u = AuthUser::from(&session.user);
    let group = match load_group_row(pool, group_uuid, session.user.id, false).await {
        Ok(Some(g)) if authz::decide_group_read(&auth_u, &g.to_authz()) => g,
        Ok(_) => return json_err(StatusCode::NOT_FOUND, authz::MSG_NOT_FOUND),
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    match format_group_out(pool, &group, &auth_u).await {
        Ok(out) => (StatusCode::OK, Json(json!({ "group": out }))).into_response(),
        Err(_) => json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    }
}

/// Updates a share group's name and/or member list (`PATCH /api/groups/{id}`).
pub async fn groups_patch(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(id_str): AxumPath<String>,
    Json(body): Json<GroupPatchBody>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.write",
        "PATCH /api/groups/{id}",
        false,
        true,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let Some(group_uuid) = parse_uuid_str(&id_str) else {
        return json_err(StatusCode::NOT_FOUND, authz::MSG_NOT_FOUND);
    };

    let next_name = match body.name {
        Some(ref raw) => Some(match validate_group_name(raw) {
            Ok(n) => n,
            Err(resp) => return resp,
        }),
        None => None,
    };

    let pool = state.db.pool();
    let mut tx = match pool.begin().await {
        Ok(t) => t,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let auth_u = AuthUser::from(&session.user);
    let group = match load_group_row(&mut *tx, group_uuid, session.user.id, true).await {
        Ok(Some(g)) if authz::decide_group_read(&auth_u, &g.to_authz()) => g,
        Ok(_) => {
            let _ = tx.rollback().await;
            return json_err(StatusCode::NOT_FOUND, authz::MSG_NOT_FOUND);
        }
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    if !authz::decide_group_manage(&auth_u, &group.to_authz()) {
        let _ = tx.rollback().await;
        return json_err(StatusCode::FORBIDDEN, authz::MSG_FORBIDDEN);
    }

    if let Some(ref name) = next_name {
        if let Err(e) = sqlx::query("UPDATE community.share_groups SET name = $1 WHERE id = $2")
            .bind(name)
            .bind(group.id)
            .execute(&mut *tx)
            .await
        {
            let _ = tx.rollback().await;
            if is_unique_violation(&e) {
                return bad_req("이미 쓰는 그룹 이름입니다");
            }
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
        }
    }

    let (removed, added) = if let Some(ref members) = body.members {
        match sync_group_members_in_tx(&mut tx, &session.user, &group, members, &state).await {
            Ok(res) => res,
            Err(resp) => {
                let _ = tx.rollback().await;
                return resp;
            }
        }
    } else {
        (Vec::new(), Vec::new())
    };

    if tx.commit().await.is_err() {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    for _ in removed {
        audit_community(
            &state,
            &ctx,
            Some(&session.user),
            "group.member_remove",
            Some("system"),
            Some(group.id),
            None,
            "allow",
            None,
            Some(&json!({})),
            "공유 그룹 구성원 제거",
        )
        .await;
    }
    for _ in added {
        audit_community(
            &state,
            &ctx,
            Some(&session.user),
            "group.member_add",
            Some("system"),
            Some(group.id),
            None,
            "allow",
            None,
            Some(&json!({})),
            "공유 그룹 구성원 추가",
        )
        .await;
    }

    (
        StatusCode::OK,
        Json(json!({ "ok": true, "id": group_uuid.to_string() })),
    )
        .into_response()
}

/// Soft-deletes a share group and removes its memberships (`DELETE /api/groups/{id}`).
pub async fn groups_delete(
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
        "DELETE /api/groups/{id}",
        false,
        true,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let Some(group_uuid) = parse_uuid_str(&id_str) else {
        return json_err(StatusCode::NOT_FOUND, authz::MSG_NOT_FOUND);
    };

    let pool = state.db.pool();
    let mut tx = match pool.begin().await {
        Ok(t) => t,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let auth_u = AuthUser::from(&session.user);
    let group = match load_group_row(&mut *tx, group_uuid, session.user.id, true).await {
        Ok(Some(g)) if authz::decide_group_read(&auth_u, &g.to_authz()) => g,
        Ok(_) => {
            let _ = tx.rollback().await;
            return json_err(StatusCode::NOT_FOUND, authz::MSG_NOT_FOUND);
        }
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    if !authz::decide_group_manage(&auth_u, &group.to_authz()) {
        let _ = tx.rollback().await;
        return json_err(StatusCode::FORBIDDEN, authz::MSG_FORBIDDEN);
    }

    if sqlx::query("UPDATE community.share_groups SET deleted_at = now() WHERE id = $1")
        .bind(group.id)
        .execute(&mut *tx)
        .await
        .is_err()
    {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    let (removed, _) =
        match sync_group_members_in_tx(&mut tx, &session.user, &group, &[], &state).await {
            Ok(res) => res,
            Err(resp) => {
                let _ = tx.rollback().await;
                return resp;
            }
        };

    if tx.commit().await.is_err() {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    audit_community(
        &state,
        &ctx,
        Some(&session.user),
        "group.delete",
        Some("system"),
        Some(group.id),
        None,
        "allow",
        None,
        Some(&json!({})),
        "공유 그룹 삭제",
    )
    .await;
    for _ in removed {
        audit_community(
            &state,
            &ctx,
            Some(&session.user),
            "group.member_remove",
            Some("system"),
            Some(group.id),
            None,
            "allow",
            None,
            Some(&json!({})),
            "공유 그룹 구성원 제거",
        )
        .await;
    }

    (
        StatusCode::OK,
        Json(json!({ "ok": true, "id": group_uuid.to_string() })),
    )
        .into_response()
}

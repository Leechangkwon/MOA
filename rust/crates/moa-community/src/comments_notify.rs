use std::collections::{HashMap, HashSet};

use axum::extract::{Extension, Path as AxumPath, Query, State};
use axum::http::{HeaderMap, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::{json, Map, Value};
use sqlx::{FromRow, PgPool};
use uuid::Uuid;

use moa_core::authz::{can_admin, can_community_write, PermissionSpec};
use moa_core::RequestContext;
use moa_db::models::UserRow;

use crate::anon::{
    community_anon_assign_alias_tx, community_anon_audit_detail, community_anon_label,
    community_anon_label_map, community_anon_person_from_map,
};
use crate::authz::{
    authz_error_message, decide_comment_change, decide_comment_create, decide_comment_hide,
    decide_comment_resolve, decide_mention_target, decide_page_read, decide_reads_view, AuthUser,
    CommentRow,
};
use crate::boards_handlers::{
    clean_plain_text, clean_single_line_text, target_title_30, to_auth_page_row, to_auth_user,
};
use crate::context::{
    audit_community, bad_req, json_err, parse_pos_num, parse_uuid_str, require_community,
    CommunityState,
};
use crate::shared_sql::{
    community_page_is_anon, community_page_row, community_page_row_by_id,
    community_page_rows_by_public_ids_nodoc, load_user_permissions, PageRow,
};

/// Maximum comment body length in characters.
const MAX_COMMENT_LEN: usize = 2000;
/// Maximum quote excerpt length on an inline comment.
const MAX_QUOTE_LEN: usize = 400;
/// Maximum mention_status lookups per `comments_list` call.
const MENTION_STATUS_MAX: usize = 20;
/// Maximum linked page/task preview lookups per `comments_list` call.
const LINK_PREVIEW_MAX: usize = 40;

/// Shared RBAC-filtered link preview resolver (`decide_page_read` per target UUID).
async fn resolve_readable_link_previews(
    pool: &PgPool,
    uuids: &[Uuid],
    viewer: &UserRow,
    auth_user: &AuthUser,
    perms: &[PermissionSpec],
) -> Map<String, Value> {
    let mut out = Map::new();
    if uuids.is_empty() {
        return out;
    }
    let Ok(rows) = community_page_rows_by_public_ids_nodoc(pool, uuids, viewer).await else {
        return out;
    };
    for lr in &rows {
        let target_auth_page = to_auth_page_row(lr);
        if !decide_page_read(auth_user, &target_auth_page, perms).0 {
            continue;
        }
        let kind = if lr.db_self_id.is_some() && lr.db_self_purpose.is_some() {
            "project"
        } else if lr.database_id.is_some() && lr.db_row_purpose.is_some() {
            "task"
        } else {
            "doc"
        };
        let trimmed_title = lr.title.trim();
        let title = if trimmed_title.is_empty() {
            "제목 없음"
        } else {
            trimmed_title
        };
        let done = lr.status.as_deref() == Some("done") || lr.completed_at.is_some();
        out.insert(
            lr.public_id.to_string(),
            json!({
                "kind": kind,
                "title": title,
                "status": lr.status,
                "done": done,
                "project_id": lr.db_row_page_public_id.map(|u| u.to_string()),
            }),
        );
    }
    out
}

#[derive(Debug, Deserialize)]
pub struct LinkPreviewsQuery {
    pub ids: Option<String>,
}

/// `GET /community/api/link-previews?ids=...` — Resolves readable page/task titles for live comment composer chips.
pub async fn link_previews_get(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Query(q): Query<LinkPreviewsQuery>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.read",
        "GET /api/link-previews",
        false,
        false,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let mut uuids: Vec<Uuid> = Vec::new();
    let mut seen: HashSet<Uuid> = HashSet::new();
    if let Some(raw_ids) = q.ids.as_deref() {
        for tok in raw_ids.split(',') {
            let trimmed = tok.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Ok(uuid) = Uuid::parse_str(trimmed) {
                if uuids.len() < LINK_PREVIEW_MAX && seen.insert(uuid) {
                    uuids.push(uuid);
                }
            }
        }
    }

    let pool = state.db.pool();
    let perms = match load_user_permissions(pool, &session.user.role).await {
        Ok(p) => p,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };
    let auth_user = to_auth_user(&session.user);
    let link_previews =
        resolve_readable_link_previews(pool, &uuids, &session.user, &auth_user, &perms).await;

    (
        StatusCode::OK,
        Json(json!({ "link_previews": Value::Object(link_previews) })),
    )
        .into_response()
}

/// Extracts unique internal page/task UUIDs referenced in comment links (`/community/p/<uuid>`, `?task=<uuid>`).
pub fn community_linked_uuids_in(text: &str) -> Vec<Uuid> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut i = 0usize;

    while i < bytes.len() {
        let rest = &bytes[i..];
        let offset = if rest.len() >= 13 && rest[..13].eq_ignore_ascii_case(b"/community/p/") {
            Some(13usize)
        } else if rest.len() >= 6
            && (rest[0] == b'?' || rest[0] == b'&')
            && rest[1..6].eq_ignore_ascii_case(b"task=")
        {
            Some(6usize)
        } else {
            None
        };

        if let Some(off) = offset {
            let start = i + off;
            if start + 36 <= bytes.len() {
                let boundary_ok = start + 36 == bytes.len()
                    || !(bytes[start + 36].is_ascii_hexdigit() || bytes[start + 36] == b'-');
                if boundary_ok {
                    if let Ok(candidate) = std::str::from_utf8(&bytes[start..start + 36]) {
                        if let Ok(uuid) = Uuid::parse_str(candidate) {
                            if seen.insert(uuid) {
                                out.push(uuid);
                            }
                            i = start + 36;
                            continue;
                        }
                    }
                }
            }
        }
        i += 1;
    }

    out
}

/// Database row for a single comment joined with author and parent UUID metadata.
#[derive(Debug, Clone, FromRow)]
pub struct DbCommentRow {
    pub id: i64,
    pub public_id: Uuid,
    pub page_id: i64,
    pub parent_comment_id: Option<i64>,
    pub parent_public_id: Option<Uuid>,
    pub block_id: Option<Uuid>,
    pub quote: Option<String>,
    pub body: String,
    pub author_id: i64,
    pub resolved_at: Option<DateTime<Utc>>,
    pub resolved_by: Option<i64>,
    pub hidden_at: Option<DateTime<Utc>>,
    pub hidden_by: Option<i64>,
    pub deleted_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub author_username: String,
    pub author_display_name: Option<String>,
}

/// Maps `DbCommentRow` into `crate::authz::CommentRow`.
pub fn to_auth_comment_row(c: &DbCommentRow) -> CommentRow {
    CommentRow {
        id: c.id,
        page_id: c.page_id,
        author_id: c.author_id,
        parent_comment_id: c.parent_comment_id,
        deleted_at: c.deleted_at,
        hidden_at: c.hidden_at,
        created_at: c.created_at,
    }
}

/// Fetches a live (not soft-deleted) comment by numeric ID.
pub async fn community_comment_row(
    pool: &PgPool,
    comment_id: i64,
) -> Result<Option<DbCommentRow>, sqlx::Error> {
    sqlx::query_as::<_, DbCommentRow>(
        "SELECT c.id, c.public_id, c.page_id, c.parent_comment_id, \
                par.public_id AS parent_public_id, c.block_id, c.quote, c.body, \
                c.author_id, c.resolved_at, c.resolved_by, c.hidden_at, c.hidden_by, \
                c.deleted_at, c.created_at, c.updated_at, \
                u.username AS author_username, u.display_name AS author_display_name \
           FROM community.comments c \
           JOIN public.users u ON u.id = c.author_id \
           LEFT JOIN community.comments par ON par.id = c.parent_comment_id \
          WHERE c.id = $1 AND c.deleted_at IS NULL",
    )
    .bind(comment_id)
    .fetch_optional(pool)
    .await
}

/// Fetches a live (not soft-deleted) comment by UUID `public_id`.
pub async fn community_comment_row_by_public_id(
    pool: &PgPool,
    public_id: Uuid,
) -> Result<Option<DbCommentRow>, sqlx::Error> {
    sqlx::query_as::<_, DbCommentRow>(
        "SELECT c.id, c.public_id, c.page_id, c.parent_comment_id, \
                par.public_id AS parent_public_id, c.block_id, c.quote, c.body, \
                c.author_id, c.resolved_at, c.resolved_by, c.hidden_at, c.hidden_by, \
                c.deleted_at, c.created_at, c.updated_at, \
                u.username AS author_username, u.display_name AS author_display_name \
           FROM community.comments c \
           JOIN public.users u ON u.id = c.author_id \
           LEFT JOIN community.comments par ON par.id = c.parent_comment_id \
          WHERE c.public_id = $1 AND c.deleted_at IS NULL",
    )
    .bind(public_id)
    .fetch_optional(pool)
    .await
}

/// Resolves a comment by UUID and verifies the caller can read its page (`decide_page_read`),
/// returning `(comment, page, perms, board_only_since)`.
pub async fn community_comment_gate(
    pool: &PgPool,
    viewer: &UserRow,
    comment_public_id: Uuid,
) -> Result<Option<(DbCommentRow, PageRow, Vec<PermissionSpec>, Option<DateTime<Utc>>)>, sqlx::Error>
{
    let Some(comment) = community_comment_row_by_public_id(pool, comment_public_id).await? else {
        return Ok(None);
    };
    let Some(page) = community_page_row_by_id(pool, comment.page_id, viewer, false, false, false).await? else {
        return Ok(None);
    };
    let perms = load_user_permissions(pool, &viewer.role).await?;
    let auth_user = to_auth_user(viewer);
    let auth_page = to_auth_page_row(&page);
    let (ok, reason) = decide_page_read(&auth_user, &auth_page, &perms);
    if !ok {
        return Ok(None);
    }
    let since = if reason == "board" && page.space_kind == "personal" {
        page.published_at
    } else {
        None
    };
    if let Some(s) = since {
        if comment.created_at < s {
            return Ok(None);
        }
    }
    Ok(Some((comment, page, perms, since)))
}

/// Extracts unique lowercased `@username` tokens from comment text (matching PHP `community_mentions_in`).
pub fn community_mentions_in(text: &str) -> Vec<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut i = 0usize;

    while i < bytes.len() {
        if bytes[i] == b'@' {
            let prev_ok = if i == 0 {
                true
            } else {
                let prev = text[..i].chars().next_back().unwrap_or(' ');
                prev.is_whitespace() || prev == '(' || prev == '['
            };
            if prev_ok {
                let mut j = i + 1;
                while j < bytes.len() {
                    let b = bytes[j];
                    if b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-') {
                        j += 1;
                    } else {
                        break;
                    }
                }
                let token = &text[i + 1..j];
                if (2..=32).contains(&token.len()) {
                    let lower = token.to_ascii_lowercase();
                    if seen.insert(lower.clone()) {
                        out.push(lower);
                    }
                }
                i = j;
                continue;
            }
        }
        i += 1;
    }

    out
}

/// Inserts a notification row into `community.notifications`.
#[allow(clippy::too_many_arguments)]
pub async fn community_notify(
    pool: &PgPool,
    recipient_id: i64,
    kind: &str,
    actor_id: Option<i64>,
    page_id: Option<i64>,
    comment_id: Option<i64>,
    _report_id: Option<i64>,
    _meta: Option<Value>,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO community.notifications \
             (user_id, kind, actor_id, page_id, comment_id) \
         VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(recipient_id)
    .bind(kind)
    .bind(actor_id)
    .bind(page_id)
    .bind(comment_id)
    .execute(pool)
    .await?;
    Ok(())
}

/// Shared moderation helper for hiding/unhiding a comment (used by `comment_hide` and `report_resolve`).
pub async fn community_comment_hide_write(
    state: &CommunityState,
    ctx: &RequestContext,
    actor: &UserRow,
    comment: &DbCommentRow,
    page: &PageRow,
    hide: bool,
    reason: &str,
    from_report_id: Option<i64>,
) -> Result<Value, Response> {
    let auth_user = to_auth_user(actor);
    let auth_page = to_auth_page_row(page);
    let (ok, deny_reason) = decide_comment_hide(&auth_user, &auth_page);
    if !ok {
        audit_community(
            state,
            ctx,
            Some(actor),
            if hide { "comment.hide" } else { "comment.unhide" },
            Some("comment"),
            Some(comment.id),
            Some(&target_title_30(&page.title)),
            "deny",
            Some(deny_reason),
            Some(&json!({ "page_id": page.id, "comment_id": comment.public_id.to_string() })),
            if hide { "댓글 가리기 거부" } else { "댓글 가리기 해제 거부" },
        )
        .await;
        return Err(json_err(
            StatusCode::FORBIDDEN,
            authz_error_message(deny_reason),
        ));
    }

    let pool = state.db.pool();
    if hide {
        sqlx::query(
            "UPDATE community.comments \
                SET hidden_at = COALESCE(hidden_at, now()), \
                    hidden_by = COALESCE(hidden_by, $2), \
                    updated_at = now() \
              WHERE id = $1 AND deleted_at IS NULL",
        )
        .bind(comment.id)
        .bind(actor.id)
        .execute(pool)
        .await
        .map_err(|_| json_err(StatusCode::INTERNAL_SERVER_ERROR, "댓글 상태를 변경하지 못했습니다."))?;
    } else {
        sqlx::query(
            "UPDATE community.comments \
                SET hidden_at = NULL, \
                    hidden_by = NULL, \
                    updated_at = now() \
              WHERE id = $1 AND deleted_at IS NULL",
        )
        .bind(comment.id)
        .execute(pool)
        .await
        .map_err(|_| json_err(StatusCode::INTERNAL_SERVER_ERROR, "댓글 상태를 변경하지 못했습니다."))?;
    }

    if hide && comment.author_id != actor.id {
        let mut extra = Map::new();
        if let Some(rid) = from_report_id {
            extra.insert("report_id".to_string(), json!(rid));
        }
        if !reason.is_empty() {
            extra.insert("reason".to_string(), json!(reason));
        }
        let _ = community_notify(
            pool,
            comment.author_id,
            "moderated",
            Some(actor.id),
            Some(page.id),
            Some(comment.id),
            from_report_id,
            if extra.is_empty() {
                None
            } else {
                Some(Value::Object(extra))
            },
        )
        .await;
    }

    let mut detail = Map::new();
    detail.insert("page_public_id".to_string(), json!(page.public_id.to_string()));
    detail.insert("comment_id".to_string(), json!(comment.id));
    if !reason.is_empty() {
        detail.insert("reason".to_string(), json!(reason));
    }
    if let Some(rid) = from_report_id {
        detail.insert("report_id".to_string(), json!(rid));
    }
    let detail = community_anon_audit_detail(&auth_page, detail);

    audit_community(
        state,
        ctx,
        Some(actor),
        if hide { "comment.hide" } else { "comment.unhide" },
        Some("comment"),
        Some(comment.id),
        Some(&target_title_30(&page.title)),
        "allow",
        None,
        Some(&Value::Object(detail)),
        if hide { "댓글 가리기" } else { "댓글 가리기 해제" },
    )
    .await;

    Ok(json!({
        "comment": {
            "id": comment.public_id.to_string(),
            "hidden": hide,
        }
    }))
}

#[allow(clippy::too_many_arguments)]
fn format_comment_json(
    c: &DbCommentRow,
    viewer: &AuthUser,
    page: &PageRow,
    auth_page: &crate::authz::PageRow,
    is_anon: bool,
    anon_map: &HashMap<i64, String>,
    helpful_count: i64,
    helped_by_me: bool,
    can_hide: bool,
) -> Value {
    let deleted = c.deleted_at.is_some();
    let hidden = c.hidden_at.is_some();
    let is_author = c.author_id == viewer.id;
    let auth_comment = to_auth_comment_row(c);
    let (can_edit, _) = decide_comment_change(viewer, &auth_comment);
    let (can_resolve, _) = if c.parent_comment_id.is_none() {
        decide_comment_resolve(viewer, auth_page, &auth_comment)
    } else {
        (false, "")
    };

    let show_body = !deleted && (!hidden || is_author || can_hide);

    let author_json = if !show_body {
        Value::Null
    } else if is_anon {
        if let Some(person) =
            community_anon_person_from_map(page.author_id.unwrap_or(0), Some(c.author_id), viewer.id, anon_map)
        {
            json!({
                "username": person.username,
                "display_name": person.display_name,
                "anon": person.anon,
                "is_me": person.is_me,
            })
        } else {
            json!({
                "username": Value::Null,
                "display_name": "익명",
                "anon": true,
                "is_me": is_author,
            })
        }
    } else {
        json!({
            "username": c.author_username,
            "display_name": c.author_display_name,
        })
    };

    json!({
        "id": c.public_id.to_string(),
        "parent_id": c.parent_public_id.map(|u| u.to_string()),
        "block_id": if show_body { c.block_id.map(|u| u.to_string()) } else { None },
        "quote": if show_body { c.quote.clone() } else { None },
        "body": if show_body { Some(c.body.clone()) } else { None },
        "hidden": hidden,
        "deleted": deleted,
        "author": author_json,
        "created_at": c.created_at.to_rfc3339(),
        "edited": !deleted && c.updated_at != c.created_at,
        "resolved": show_body && c.resolved_at.is_some(),
        "helpful": if show_body { helpful_count } else { 0 },
        "helped": show_body && helped_by_me,
        "can_edit": can_edit && !hidden,
        "can_hide": can_hide && !deleted,
        "can_resolve": can_resolve,
    })
}

async fn load_all_permissions_map(
    pool: &PgPool,
) -> Result<HashMap<String, Vec<PermissionSpec>>, sqlx::Error> {
    #[derive(FromRow)]
    struct PRow {
        role: String,
        access_level: String,
        can_read: bool,
        can_upload: bool,
    }
    let rows = sqlx::query_as::<_, PRow>(
        "SELECT role, access_level, can_read, can_upload FROM permissions",
    )
    .fetch_all(pool)
    .await?;
    let mut map: HashMap<String, Vec<PermissionSpec>> = HashMap::new();
    for r in rows {
        map.entry(r.role).or_default().push(PermissionSpec {
            access_level: r.access_level,
            can_read: r.can_read,
            can_upload: r.can_upload,
        });
    }
    Ok(map)
}

/// `GET /community/api/pages/{id}/comments` — Lists comments, helpful counts, and mention_status.
pub async fn comments_list(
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
        "GET /api/pages/{id}/comments",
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
        return json_err(StatusCode::NOT_FOUND, "페이지를 찾을 수 없습니다.");
    };

    let pool = state.db.pool();
    let page = match community_page_row(pool, public_id, &session.user).await {
        Ok(Some(r)) => r,
        Ok(None) => return json_err(StatusCode::NOT_FOUND, "페이지를 찾을 수 없습니다."),
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };
    let perms = match load_user_permissions(pool, &session.user.role).await {
        Ok(p) => p,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let auth_user = to_auth_user(&session.user);
    let auth_page = to_auth_page_row(&page);
    let (can_view, read_reason) = decide_page_read(&auth_user, &auth_page, &perms);
    if !can_view {
        return json_err(StatusCode::NOT_FOUND, "페이지를 찾을 수 없습니다.");
    }

    let since: Option<DateTime<Utc>> = if read_reason == "board" && page.space_kind == "personal" {
        page.published_at
    } else {
        None
    };

    let rows = match sqlx::query_as::<_, DbCommentRow>(
        "SELECT c.id, c.public_id, c.page_id, c.parent_comment_id, \
                par.public_id AS parent_public_id, c.block_id, c.quote, c.body, \
                c.author_id, c.resolved_at, c.resolved_by, c.hidden_at, c.hidden_by, \
                c.deleted_at, c.created_at, c.updated_at, \
                u.username AS author_username, u.display_name AS author_display_name \
           FROM community.comments c \
           JOIN public.users u ON u.id = c.author_id \
           LEFT JOIN community.comments par ON par.id = c.parent_comment_id \
          WHERE c.page_id = $1 \
            AND c.created_at >= COALESCE($2, '-infinity'::timestamptz) \
            AND (par.id IS NULL OR par.created_at >= COALESCE($2, '-infinity'::timestamptz)) \
            AND (c.deleted_at IS NULL \
                 OR EXISTS (SELECT 1 FROM community.comments k WHERE k.parent_comment_id = c.id AND k.deleted_at IS NULL)) \
          ORDER BY c.created_at ASC, c.id ASC \
          LIMIT 500",
    )
    .bind(page.id)
    .bind(since)
    .fetch_all(pool)
    .await
    {
        Ok(r) => r,
        Err(_) => {
            return json_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "댓글을 불러오지 못했습니다.",
            );
        }
    };

    let comment_ids: Vec<i64> = rows.iter().map(|c| c.id).collect();
    #[derive(FromRow)]
    struct ReactionAgg {
        comment_id: i64,
        cnt: i64,
        mine: bool,
    }
    let mut react_map: HashMap<i64, (i64, bool)> = HashMap::new();
    if !comment_ids.is_empty() {
        if let Ok(aggs) = sqlx::query_as::<_, ReactionAgg>(
            "SELECT comment_id, COUNT(*)::bigint AS cnt, \
                    COALESCE(bool_or(user_id = $2), false) AS mine \
               FROM community.comment_reactions \
              WHERE comment_id = ANY($1) AND kind = 'helpful' \
              GROUP BY comment_id",
        )
        .bind(&comment_ids)
        .bind(session.user.id)
        .fetch_all(pool)
        .await
        {
            for a in aggs {
                react_map.insert(a.comment_id, (a.cnt, a.mine));
            }
        }
    }

    let is_anon = community_page_is_anon(&page);
    let anon_map = if is_anon {
        let user_ids: Vec<i64> = rows.iter().map(|c| c.author_id).collect();
        community_anon_label_map(pool, page.id, page.author_id.unwrap_or(0), &user_ids)
            .await
            .unwrap_or_default()
    } else {
        HashMap::new()
    };

    let (can_comment, _) = decide_comment_create(&auth_user, &auth_page);
    let (can_hide, _) = decide_comment_hide(&auth_user, &auth_page);

    let mut mention_names: Vec<String> = Vec::new();
    let mut mention_seen: HashSet<String> = HashSet::new();
    let mut linked_uuids: Vec<Uuid> = Vec::new();
    let mut linked_seen: HashSet<Uuid> = HashSet::new();
    let mut items: Vec<Value> = Vec::with_capacity(rows.len());

    for c in &rows {
        let deleted = c.deleted_at.is_some();
        let hidden = c.hidden_at.is_some();
        let show_body = !deleted && (!hidden || c.author_id == session.user.id || can_hide);
        if show_body {
            for u in community_linked_uuids_in(&c.body) {
                if linked_uuids.len() < LINK_PREVIEW_MAX && linked_seen.insert(u) {
                    linked_uuids.push(u);
                }
            }
            if !is_anon {
                for m in community_mentions_in(&c.body) {
                    if mention_names.len() < MENTION_STATUS_MAX && mention_seen.insert(m.clone()) {
                        mention_names.push(m);
                    }
                }
            }
        }
        let (cnt, mine) = react_map.get(&c.id).copied().unwrap_or((0, false));
        items.push(format_comment_json(
            c,
            &auth_user,
            &page,
            &auth_page,
            is_anon,
            &anon_map,
            cnt,
            mine,
            can_hide,
        ));
    }

    let mut mention_status = Map::new();
    if !mention_names.is_empty() && !is_anon {
        #[derive(FromRow)]
        struct MUser {
            id: i64,
            username: String,
            display_name: Option<String>,
            role: String,
            team_id: Option<i64>,
            is_active: bool,
        }
        if let Ok(users) = sqlx::query_as::<_, MUser>(
            "SELECT id, username, display_name, role, team_id, is_active \
               FROM public.users WHERE lower(username) = ANY($1)",
        )
        .bind(&mention_names)
        .fetch_all(pool)
        .await
        {
            let perm_map = load_all_permissions_map(pool).await.unwrap_or_default();
            let by_name: HashMap<String, MUser> = users
                .into_iter()
                .map(|u| (u.username.to_ascii_lowercase(), u))
                .collect();

            for name in &mention_names {
                if let Some(u) = by_name.get(name) {
                    let target_auth = AuthUser {
                        id: u.id,
                        role: u.role.clone(),
                        team_id: u.team_id,
                        is_active: u.is_active,
                        reauth_fresh: false,
                    };
                    let t_perms = perm_map.get(&u.role).map(Vec::as_slice).unwrap_or(&[]);
                    if decide_mention_target(Some(&target_auth), &auth_page, t_perms).0 {
                        mention_status.insert(
                            name.clone(),
                            json!({ "ok": true, "display_name": u.display_name }),
                        );
                    } else {
                        mention_status.insert(name.clone(), json!({ "ok": false }));
                    }
                } else {
                    mention_status.insert(name.clone(), json!({ "ok": false }));
                }
            }
        }
    }

    let link_previews =
        resolve_readable_link_previews(pool, &linked_uuids, &session.user, &auth_user, &perms).await;

    (
        StatusCode::OK,
        Json(json!({
            "comments": items,
            "can_comment": can_comment,
            "can_hide": can_hide,
            "mention_status": Value::Object(mention_status),
            "link_previews": Value::Object(link_previews),
        })),
    )
        .into_response()
}

/// `POST /community/api/pages/{id}/comments` — Creates a comment or 1-level reply.
pub async fn comments_create(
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
        "community.write",
        "POST /api/pages/{id}/comments",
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
        return json_err(StatusCode::NOT_FOUND, "페이지를 찾을 수 없습니다.");
    };
    let idem_key = match crate::work_asana_handlers::extract_idempotency_key(&headers) {
        Ok(k) => k,
        Err(resp) => return resp,
    };
    let Ok(Json(val)) = body else {
        return bad_req("JSON 요청 본문이 필요합니다.");
    };
    let Some(obj) = val.as_object() else {
        return bad_req("JSON 객체가 필요합니다.");
    };
    let req_hash = crate::work_asana_handlers::request_body_hash(&val);
    if let Some(k) = idem_key {
        match crate::work_asana_handlers::idempotency_check(
            state.db.pool(),
            session.user.id,
            "POST /api/pages/{id}/comments",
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

    let raw_body = obj.get("body").and_then(Value::as_str).unwrap_or("");
    let body_text = clean_plain_text(raw_body, MAX_COMMENT_LEN);
    if body_text.is_empty() {
        return bad_req("댓글 내용을 입력하세요.");
    }

    let parent_uuid = match obj.get("parent_id") {
        None | Some(Value::Null) => None,
        Some(v) => match v.as_str().and_then(parse_uuid_str) {
            Some(u) => Some(u),
            None => return bad_req("잘못된 상위 댓글 ID입니다."),
        },
    };
    let block_id = match obj.get("block_id") {
        None | Some(Value::Null) => None,
        Some(v) => match v.as_str() {
            Some(s) if s.trim().is_empty() => None,
            Some(s) => match parse_uuid_str(s.trim()) {
                Some(u) => Some(u),
                None => return bad_req("잘못된 블록 ID입니다."),
            },
            None => return bad_req("잘못된 블록 ID입니다."),
        },
    };
    let quote = obj
        .get("quote")
        .and_then(Value::as_str)
        .map(|s| clean_single_line_text(s, MAX_QUOTE_LEN))
        .filter(|s| !s.is_empty());

    let pool = state.db.pool();
    let page = match community_page_row(pool, public_id, &session.user).await {
        Ok(Some(r)) => r,
        Ok(None) => return json_err(StatusCode::NOT_FOUND, "페이지를 찾을 수 없습니다."),
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };
    let perms = match load_user_permissions(pool, &session.user.role).await {
        Ok(p) => p,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let auth_user = to_auth_user(&session.user);
    let auth_page = to_auth_page_row(&page);
    if !decide_page_read(&auth_user, &auth_page, &perms).0 {
        return json_err(StatusCode::NOT_FOUND, "페이지를 찾을 수 없습니다.");
    }
    let (ok, reason) = decide_comment_create(&auth_user, &auth_page);
    if !ok {
        audit_community(
            &state,
            &ctx,
            Some(&session.user),
            "comment.create",
            Some("page"),
            Some(page.id),
            Some(&target_title_30(&page.title)),
            "deny",
            Some(reason),
            Some(&json!({ "public_id": public_id.to_string() })),
            "댓글 작성 거부",
        )
        .await;
        return json_err(StatusCode::FORBIDDEN, authz_error_message(reason));
    }

    let mut parent_db_id: Option<i64> = None;
    let mut parent_author_id: Option<i64> = None;
    if let Some(puuid) = parent_uuid {
        let parent = match community_comment_row_by_public_id(pool, puuid).await {
            Ok(Some(c)) => c,
            Ok(None) => return json_err(StatusCode::NOT_FOUND, "상위 댓글을 찾을 수 없습니다."),
            Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
        };
        if parent.page_id != page.id {
            return bad_req("같은 페이지의 댓글에만 답글을 달 수 있습니다.");
        }
        if parent.parent_comment_id.is_some() {
            return bad_req("대댓글에는 답글을 달 수 없습니다.");
        }
        if parent.hidden_at.is_some() {
            return bad_req("가려진 댓글에는 답글을 달 수 없습니다.");
        }
        parent_db_id = Some(parent.id);
        parent_author_id = Some(parent.author_id);
    }

    let is_anon = community_page_is_anon(&page);
    let mut tx = match pool.begin().await {
        Ok(t) => t,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "댓글을 저장하지 못했습니다."),
    };

    if is_anon {
        if community_anon_assign_alias_tx(
            &mut tx,
            page.id,
            page.author_id.unwrap_or(0),
            session.user.id,
        )
        .await
        .is_err()
        {
            let _ = tx.rollback().await;
            return json_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "익명 별칭을 배정하지 못했습니다.",
            );
        }
    }

    #[derive(FromRow)]
    struct InsertedComment {
        id: i64,
        public_id: Uuid,
        created_at: DateTime<Utc>,
        updated_at: DateTime<Utc>,
    }
    let inserted = match sqlx::query_as::<_, InsertedComment>(
        "INSERT INTO community.comments (page_id, parent_comment_id, block_id, quote, author_id, body) \
         VALUES ($1, $2, $3, $4, $5, $6) \
         RETURNING id, public_id, created_at, updated_at",
    )
    .bind(page.id)
    .bind(parent_db_id)
    .bind(block_id)
    .bind(quote.as_deref())
    .bind(session.user.id)
    .bind(&body_text)
    .fetch_one(&mut *tx)
    .await
    {
        Ok(r) => r,
        Err(_) => {
            let _ = tx.rollback().await;
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "댓글을 저장하지 못했습니다.");
        }
    };

    if tx.commit().await.is_err() {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "댓글을 저장하지 못했습니다.");
    }

    let mut notified: HashSet<i64> = HashSet::new();
    notified.insert(session.user.id);

    if !is_anon {
        let mention_names = community_mentions_in(&body_text);
        if !mention_names.is_empty() {
            #[derive(FromRow)]
            struct TargetUserRow {
                id: i64,
                role: String,
                team_id: Option<i64>,
                is_active: bool,
            }
            if let Ok(targets) = sqlx::query_as::<_, TargetUserRow>(
                "SELECT id, role, team_id, is_active FROM public.users \
                  WHERE lower(username) = ANY($1) AND is_active = true",
            )
            .bind(&mention_names)
            .fetch_all(pool)
            .await
            {
                let perm_map = load_all_permissions_map(pool).await.unwrap_or_default();
                for t in targets {
                    if !notified.contains(&t.id) {
                        let target_auth = AuthUser {
                            id: t.id,
                            role: t.role.clone(),
                            team_id: t.team_id,
                            is_active: t.is_active,
                            reauth_fresh: false,
                        };
                        let t_perms = perm_map.get(&t.role).map(Vec::as_slice).unwrap_or(&[]);
                        if decide_mention_target(Some(&target_auth), &auth_page, t_perms).0
                            && community_notify(
                                pool,
                                t.id,
                                "mention",
                                Some(session.user.id),
                                Some(page.id),
                                Some(inserted.id),
                                None,
                                None,
                            )
                            .await
                            .is_ok()
                        {
                            notified.insert(t.id);
                        }
                    }
                }
            }
        }
    }

    if let Some(p_author) = parent_author_id {
        if !notified.contains(&p_author)
            && community_notify(
                pool,
                p_author,
                "reply",
                Some(session.user.id),
                Some(page.id),
                Some(inserted.id),
                None,
                None,
            )
            .await
            .is_ok()
        {
            notified.insert(p_author);
        }
    }

    let page_owner = if page.space_kind == "board" {
        page.author_id
    } else {
        page.space_owner_user_id.or(page.author_id)
    };
    if let Some(owner_id) = page_owner {
        if !notified.contains(&owner_id) {
            if community_notify(
                pool,
                owner_id,
                "comment",
                Some(session.user.id),
                Some(page.id),
                Some(inserted.id),
                None,
                None,
            )
            .await
            .is_ok()
            {
                notified.insert(owner_id);
            }
        }
    }
    if !is_anon {
        crate::work_asana_handlers::notify_collaborators(
            pool,
            &page,
            session.user.id,
            "collaborator",
            Some(inserted.id),
            &notified,
        )
        .await;
    }

    let mut detail = Map::new();
    detail.insert("page_public_id".to_string(), json!(page.public_id.to_string()));
    detail.insert("comment_id".to_string(), json!(inserted.id));
    if let Some(pid) = parent_db_id {
        detail.insert("parent_comment_id".to_string(), json!(pid));
    }
    let detail = community_anon_audit_detail(&auth_page, detail);
    audit_community(
        &state,
        &ctx,
        Some(&session.user),
        "comment.create",
        Some("comment"),
        Some(inserted.id),
        Some(&target_title_30(&page.title)),
        "allow",
        None,
        Some(&Value::Object(detail)),
        "댓글 작성",
    )
    .await;

    let anon_map = if is_anon {
        community_anon_label_map(pool, page.id, page.author_id.unwrap_or(0), &[session.user.id])
            .await
            .unwrap_or_default()
    } else {
        HashMap::new()
    };

    let comment_row = DbCommentRow {
        id: inserted.id,
        public_id: inserted.public_id,
        page_id: page.id,
        parent_comment_id: parent_db_id,
        parent_public_id: parent_uuid,
        block_id,
        quote,
        body: body_text,
        author_id: session.user.id,
        resolved_at: None,
        resolved_by: None,
        hidden_at: None,
        hidden_by: None,
        deleted_at: None,
        created_at: inserted.created_at,
        updated_at: inserted.updated_at,
        author_username: session.user.username.clone(),
        author_display_name: session.user.display_name.clone(),
    };
    let (can_hide, _) = decide_comment_hide(&auth_user, &auth_page);
    let comment_json = format_comment_json(
        &comment_row,
        &auth_user,
        &page,
        &auth_page,
        is_anon,
        &anon_map,
        0,
        false,
        can_hide,
    );

    let resp_payload = json!({ "comment": comment_json });
    if let Some(k) = idem_key {
        crate::work_asana_handlers::idempotency_store(
            pool,
            session.user.id,
            "POST /api/pages/{id}/comments",
            k,
            &req_hash,
            StatusCode::CREATED,
            &resp_payload,
        )
        .await;
    }

    (StatusCode::CREATED, Json(resp_payload)).into_response()
}

/// `PATCH /community/api/comments/{id}` — Edits an existing comment authored by caller.
pub async fn comment_update(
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
        "community.write",
        "PATCH /api/comments/{id}",
        false,
        true,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let Some(comment_uuid) = parse_uuid_str(&id_str) else {
        return json_err(StatusCode::NOT_FOUND, "댓글을 찾을 수 없습니다.");
    };
    let Ok(Json(val)) = body else {
        return bad_req("JSON 요청 본문이 필요합니다.");
    };
    let raw_body = val
        .as_object()
        .and_then(|o| o.get("body"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let body_text = clean_plain_text(raw_body, MAX_COMMENT_LEN);
    if body_text.is_empty() {
        return bad_req("댓글 내용을 입력하세요.");
    }

    let pool = state.db.pool();
    let Some((comment, page, _, _)) = (match community_comment_gate(pool, &session.user, comment_uuid).await {
        Ok(res) => res,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    }) else {
        return json_err(StatusCode::NOT_FOUND, "댓글을 찾을 수 없습니다.");
    };

    let auth_user = to_auth_user(&session.user);
    let auth_comment = to_auth_comment_row(&comment);
    let auth_page = to_auth_page_row(&page);
    let (ok, reason) = decide_comment_change(&auth_user, &auth_comment);
    if !ok {
        audit_community(
            &state,
            &ctx,
            Some(&session.user),
            "comment.update",
            Some("comment"),
            Some(comment.id),
            Some(&target_title_30(&page.title)),
            "deny",
            Some(reason),
            Some(&json!({ "page_id": page.id })),
            "댓글 수정 거부",
        )
        .await;
        return json_err(StatusCode::FORBIDDEN, authz_error_message(reason));
    }
    if comment.hidden_at.is_some() {
        return json_err(StatusCode::FORBIDDEN, "가려진 댓글은 수정할 수 없습니다.");
    }

    let updated_at: DateTime<Utc> = match sqlx::query_scalar(
        "UPDATE community.comments \
            SET body = $2, updated_at = now() \
          WHERE id = $1 AND deleted_at IS NULL \
          RETURNING updated_at",
    )
    .bind(comment.id)
    .bind(&body_text)
    .fetch_one(pool)
    .await
    {
        Ok(ts) => ts,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "댓글을 수정하지 못했습니다."),
    };

    let mut detail = Map::new();
    detail.insert("page_public_id".to_string(), json!(page.public_id.to_string()));
    detail.insert("comment_id".to_string(), json!(comment.id));
    let detail = community_anon_audit_detail(&auth_page, detail);
    audit_community(
        &state,
        &ctx,
        Some(&session.user),
        "comment.update",
        Some("comment"),
        Some(comment.id),
        Some(&target_title_30(&page.title)),
        "allow",
        None,
        Some(&Value::Object(detail)),
        "댓글 수정",
    )
    .await;

    let mut updated_row = comment;
    updated_row.body = body_text;
    updated_row.updated_at = updated_at;

    let is_anon = community_page_is_anon(&page);
    let anon_map = if is_anon {
        community_anon_label_map(pool, page.id, page.author_id.unwrap_or(0), &[updated_row.author_id])
            .await
            .unwrap_or_default()
    } else {
        HashMap::new()
    };
    let (can_hide, _) = decide_comment_hide(&auth_user, &auth_page);
    let comment_json = format_comment_json(
        &updated_row,
        &auth_user,
        &page,
        &auth_page,
        is_anon,
        &anon_map,
        0,
        false,
        can_hide,
    );

    (StatusCode::OK, Json(json!({ "comment": comment_json }))).into_response()
}

/// `DELETE /community/api/comments/{id}` — Soft-deletes a comment (`UPDATE deleted_at`, no `DELETE`).
pub async fn comment_delete(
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
        "DELETE /api/comments/{id}",
        false,
        true,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let Some(comment_uuid) = parse_uuid_str(&id_str) else {
        return json_err(StatusCode::NOT_FOUND, "댓글을 찾을 수 없습니다.");
    };

    let pool = state.db.pool();
    let Some((comment, page, _, _)) = (match community_comment_gate(pool, &session.user, comment_uuid).await {
        Ok(res) => res,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    }) else {
        return json_err(StatusCode::NOT_FOUND, "댓글을 찾을 수 없습니다.");
    };

    let auth_user = to_auth_user(&session.user);
    let auth_comment = to_auth_comment_row(&comment);
    let auth_page = to_auth_page_row(&page);
    let (ok, reason) = decide_comment_change(&auth_user, &auth_comment);
    if !ok {
        audit_community(
            &state,
            &ctx,
            Some(&session.user),
            "comment.delete",
            Some("comment"),
            Some(comment.id),
            Some(&target_title_30(&page.title)),
            "deny",
            Some(reason),
            Some(&json!({ "page_id": page.id })),
            "댓글 삭제 거부",
        )
        .await;
        return json_err(StatusCode::FORBIDDEN, authz_error_message(reason));
    }

    if sqlx::query(
        "UPDATE community.comments \
            SET deleted_at = now(), deleted_by = $2, updated_at = now() \
          WHERE id = $1 AND deleted_at IS NULL",
    )
    .bind(comment.id)
    .bind(session.user.id)
    .execute(pool)
    .await
    .is_err()
    {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "댓글을 삭제하지 못했습니다.");
    }

    let _ = sqlx::query(
        "UPDATE community.notifications \
            SET retracted_at = COALESCE(retracted_at, now()) \
          WHERE comment_id = $1 AND retracted_at IS NULL",
    )
    .bind(comment.id)
    .execute(pool)
    .await;

    let mut detail = Map::new();
    detail.insert("page_public_id".to_string(), json!(page.public_id.to_string()));
    detail.insert("comment_id".to_string(), json!(comment.id));
    let detail = community_anon_audit_detail(&auth_page, detail);
    audit_community(
        &state,
        &ctx,
        Some(&session.user),
        "comment.delete",
        Some("comment"),
        Some(comment.id),
        Some(&target_title_30(&page.title)),
        "allow",
        None,
        Some(&Value::Object(detail)),
        "댓글 삭제",
    )
    .await;

    (StatusCode::OK, Json(json!({ "ok": true }))).into_response()
}

/// `POST`/`DELETE /community/api/comments/{id}/resolve` — Marks/unmarks a root comment thread as resolved.
pub async fn comment_resolve(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    method: Method,
    AxumPath(id_str): AxumPath<String>,
) -> Response {
    let on = method == Method::POST;
    let route_pattern = if on {
        "POST /api/comments/{id}/resolve"
    } else {
        "DELETE /api/comments/{id}/resolve"
    };
    let action = if on {
        "comment.resolve"
    } else {
        "comment.unresolve"
    };
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.write",
        route_pattern,
        false,
        true,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let Some(comment_uuid) = parse_uuid_str(&id_str) else {
        return json_err(StatusCode::NOT_FOUND, "댓글을 찾을 수 없습니다.");
    };

    let pool = state.db.pool();
    let Some((comment, page, _, _)) = (match community_comment_gate(pool, &session.user, comment_uuid).await {
        Ok(res) => res,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    }) else {
        return json_err(StatusCode::NOT_FOUND, "댓글을 찾을 수 없습니다.");
    };

    let auth_user = to_auth_user(&session.user);
    let auth_page = to_auth_page_row(&page);
    let auth_comment = to_auth_comment_row(&comment);
    let (ok, reason) = decide_comment_resolve(&auth_user, &auth_page, &auth_comment);
    if !ok {
        if reason == "not_found" {
            return json_err(StatusCode::NOT_FOUND, "댓글을 찾을 수 없습니다.");
        }
        audit_community(
            &state,
            &ctx,
            Some(&session.user),
            action,
            Some("page"),
            Some(page.id),
            Some(&target_title_30(&page.title)),
            "deny",
            Some(reason),
            Some(&json!({ "comment_id": comment.id })),
            "스레드 해결 상태 변경 거부",
        )
        .await;
        return json_err(StatusCode::FORBIDDEN, authz_error_message(reason));
    }

    if comment.resolved_at.is_some() == on {
        return (
            StatusCode::OK,
            Json(json!({
                "comment": { "id": comment.public_id.to_string(), "resolved": on },
                "changed": false,
            })),
        )
            .into_response();
    }

    let affected = if on {
        sqlx::query(
            "UPDATE community.comments SET resolved_at = now(), resolved_by = $2 \
              WHERE id = $1 AND deleted_at IS NULL AND resolved_at IS NULL",
        )
        .bind(comment.id)
        .bind(session.user.id)
        .execute(pool)
        .await
    } else {
        sqlx::query(
            "UPDATE community.comments SET resolved_at = NULL, resolved_by = NULL \
              WHERE id = $1 AND deleted_at IS NULL AND resolved_at IS NOT NULL",
        )
        .bind(comment.id)
        .execute(pool)
        .await
    };

    let changed = match affected {
        Ok(res) => res.rows_affected() > 0,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "상태를 변경하지 못했습니다."),
    };

    if changed {
        let mut detail = Map::new();
        detail.insert("granted_by".to_string(), json!(reason));
        detail.insert("comment_id".to_string(), json!(comment.id));
        let detail = community_anon_audit_detail(&auth_page, detail);
        audit_community(
            &state,
            &ctx,
            Some(&session.user),
            action,
            Some("page"),
            Some(page.id),
            Some(&target_title_30(&page.title)),
            "allow",
            None,
            Some(&Value::Object(detail)),
            if on { "스레드 해결 표시" } else { "스레드 해결 해제" },
        )
        .await;
    }

    (
        StatusCode::OK,
        Json(json!({
            "comment": { "id": comment.public_id.to_string(), "resolved": on },
            "changed": changed,
        })),
    )
        .into_response()
}

/// Convenience `POST` wrapper for `comment_resolve`.
pub async fn comment_resolve_post(
    state: State<CommunityState>,
    ctx: Extension<RequestContext>,
    headers: HeaderMap,
    path: AxumPath<String>,
) -> Response {
    comment_resolve(state, ctx, headers, Method::POST, path).await
}

/// Convenience `DELETE` wrapper for `comment_resolve`.
pub async fn comment_resolve_delete(
    state: State<CommunityState>,
    ctx: Extension<RequestContext>,
    headers: HeaderMap,
    path: AxumPath<String>,
) -> Response {
    comment_resolve(state, ctx, headers, Method::DELETE, path).await
}

/// `POST`/`DELETE /community/api/comments/{id}/helpful` — Toggles 'helpful' reaction (`kind = 'helpful'`).
pub async fn comment_helpful(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    method: Method,
    AxumPath(id_str): AxumPath<String>,
) -> Response {
    let on = method == Method::POST;
    let route_pattern = if on {
        "POST /api/comments/{id}/helpful"
    } else {
        "DELETE /api/comments/{id}/helpful"
    };
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.write",
        route_pattern,
        false,
        true,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let Some(comment_uuid) = parse_uuid_str(&id_str) else {
        return json_err(StatusCode::NOT_FOUND, "댓글을 찾을 수 없습니다.");
    };

    let pool = state.db.pool();
    let Some((comment, _, _, _)) = (match community_comment_gate(pool, &session.user, comment_uuid).await {
        Ok(res) => res,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    }) else {
        return json_err(StatusCode::NOT_FOUND, "댓글을 찾을 수 없습니다.");
    };
    if comment.hidden_at.is_some() {
        return json_err(StatusCode::NOT_FOUND, "댓글을 찾을 수 없습니다.");
    }

    if on {
        if sqlx::query(
            "INSERT INTO community.comment_reactions (comment_id, user_id, kind) \
             VALUES ($1, $2, 'helpful') ON CONFLICT DO NOTHING",
        )
        .bind(comment.id)
        .bind(session.user.id)
        .execute(pool)
        .await
        .is_err()
        {
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "반응을 저장하지 못했습니다.");
        }
    } else if sqlx::query(
        "DELETE FROM community.comment_reactions \
          WHERE comment_id = $1 AND user_id = $2 AND kind = 'helpful'",
    )
    .bind(comment.id)
    .bind(session.user.id)
    .execute(pool)
    .await
    .is_err()
    {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "반응을 취소하지 못했습니다.");
    }

    let count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*)::bigint FROM community.comment_reactions \
          WHERE comment_id = $1 AND kind = 'helpful'",
    )
    .bind(comment.id)
    .fetch_one(pool)
    .await
    .unwrap_or(0);

    (
        StatusCode::OK,
        Json(json!({
            "comment": {
                "id": comment.public_id.to_string(),
                "helped": on,
                "helpful": count,
            }
        })),
    )
        .into_response()
}

/// Convenience `POST` wrapper for `comment_helpful`.
pub async fn comment_helpful_post(
    state: State<CommunityState>,
    ctx: Extension<RequestContext>,
    headers: HeaderMap,
    path: AxumPath<String>,
) -> Response {
    comment_helpful(state, ctx, headers, Method::POST, path).await
}

/// Convenience `DELETE` wrapper for `comment_helpful`.
pub async fn comment_helpful_delete(
    state: State<CommunityState>,
    ctx: Extension<RequestContext>,
    headers: HeaderMap,
    path: AxumPath<String>,
) -> Response {
    comment_helpful(state, ctx, headers, Method::DELETE, path).await
}

/// `POST`/`DELETE /community/api/comments/{id}/hide` — Moderates (hides/unhides) a comment.
pub async fn comment_hide(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    method: Method,
    AxumPath(id_str): AxumPath<String>,
    body: Option<Json<Value>>,
) -> Response {
    let hide = method == Method::POST;
    let route_pattern = if hide {
        "POST /api/comments/{id}/hide"
    } else {
        "DELETE /api/comments/{id}/hide"
    };
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.write",
        route_pattern,
        false,
        true,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let Some(comment_uuid) = parse_uuid_str(&id_str) else {
        return json_err(StatusCode::NOT_FOUND, "댓글을 찾을 수 없습니다.");
    };
    let reason_text = body
        .as_ref()
        .and_then(|Json(v)| v.get("reason").and_then(Value::as_str))
        .map(|s| clean_single_line_text(s, 300))
        .unwrap_or_default();

    let pool = state.db.pool();
    let Some((comment, page, _, _)) = (match community_comment_gate(pool, &session.user, comment_uuid).await {
        Ok(res) => res,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    }) else {
        return json_err(StatusCode::NOT_FOUND, "댓글을 찾을 수 없습니다.");
    };

    match community_comment_hide_write(
        &state,
        &ctx,
        &session.user,
        &comment,
        &page,
        hide,
        &reason_text,
        None,
    )
    .await
    {
        Ok(val) => (StatusCode::OK, Json(val)).into_response(),
        Err(resp) => resp,
    }
}

/// Convenience `POST` wrapper for `comment_hide`.
pub async fn comment_hide_post(
    state: State<CommunityState>,
    ctx: Extension<RequestContext>,
    headers: HeaderMap,
    path: AxumPath<String>,
    body: Option<Json<Value>>,
) -> Response {
    comment_hide(state, ctx, headers, Method::POST, path, body).await
}

/// Convenience `DELETE` wrapper for `comment_hide`.
pub async fn comment_hide_delete(
    state: State<CommunityState>,
    ctx: Extension<RequestContext>,
    headers: HeaderMap,
    path: AxumPath<String>,
    body: Option<Json<Value>>,
) -> Response {
    comment_hide(state, ctx, headers, Method::DELETE, path, body).await
}

#[derive(Deserialize)]
pub struct MentionCandidatesQuery {
    pub page: Option<String>,
    pub q: Option<String>,
}

/// `GET /community/api/mention-candidates?page=<uuid>&q=<...>` — Lists mentionable active users.
pub async fn mention_candidates(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Query(query): Query<MentionCandidatesQuery>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.read",
        "GET /api/mention-candidates",
        false,
        false,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let Some(page_uuid) = query.page.as_deref().and_then(parse_uuid_str) else {
        return json_err(StatusCode::NOT_FOUND, "페이지를 찾을 수 없습니다.");
    };

    let pool = state.db.pool();
    let page = match community_page_row(pool, page_uuid, &session.user).await {
        Ok(Some(p)) => p,
        Ok(None) => return json_err(StatusCode::NOT_FOUND, "페이지를 찾을 수 없습니다."),
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };
    let perms = match load_user_permissions(pool, &session.user.role).await {
        Ok(p) => p,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };
    let auth_user = to_auth_user(&session.user);
    let auth_page = to_auth_page_row(&page);
    if !decide_page_read(&auth_user, &auth_page, &perms).0 {
        return json_err(StatusCode::NOT_FOUND, "페이지를 찾을 수 없습니다.");
    }
    if !can_community_write(&session.user.role) {
        return json_err(StatusCode::FORBIDDEN, "권한이 없습니다.");
    }
    if community_page_is_anon(&page) {
        return json_err(
            StatusCode::FORBIDDEN,
            "익명게시판 글에서는 멘션을 사용할 수 없습니다.",
        );
    }

    let q = query
        .q
        .as_deref()
        .map(|s| clean_single_line_text(s, 64))
        .unwrap_or_default();

    #[derive(FromRow)]
    struct UserCand {
        id: i64,
        username: String,
        display_name: Option<String>,
        role: String,
        team_id: Option<i64>,
        is_active: bool,
    }

    let rows = if q.is_empty() {
        sqlx::query_as::<_, UserCand>(
            "WITH wrote AS ( \
                SELECT c.author_id AS uid, max(c.created_at) AS at \
                  FROM community.comments c \
                 WHERE c.page_id = $2 AND c.deleted_at IS NULL AND c.hidden_at IS NULL \
                 GROUP BY c.author_id \
                UNION ALL \
                SELECT v.edited_by AS uid, max(v.edited_at) AS at \
                  FROM community.page_versions v \
                 WHERE v.page_id = $2 \
                 GROUP BY v.edited_by \
             ) \
             SELECT u.id, u.username, u.display_name, u.role, u.team_id, u.is_active \
               FROM public.users u \
               LEFT JOIN (SELECT uid, max(at) AS at FROM wrote GROUP BY uid) w ON w.uid = u.id \
              WHERE u.is_active = true AND u.id <> $1 \
              ORDER BY w.at DESC NULLS LAST, u.username ASC \
              LIMIT 50",
        )
        .bind(session.user.id)
        .bind(page.id)
        .fetch_all(pool)
        .await
    } else {
        let like = format!(
            "%{}%",
            q.replace('#', "##").replace('%', "#%").replace('_', "#_")
        );
        sqlx::query_as::<_, UserCand>(
            "SELECT u.id, u.username, u.display_name, u.role, u.team_id, u.is_active \
               FROM public.users u \
              WHERE u.is_active = true AND u.id <> $1 \
                AND (u.username ILIKE $2 ESCAPE '#' OR COALESCE(u.display_name, '') ILIKE $2 ESCAPE '#') \
              ORDER BY (u.username = $3) DESC, u.username ASC \
              LIMIT 20",
        )
        .bind(session.user.id)
        .bind(&like)
        .bind(&q)
        .fetch_all(pool)
        .await
    };

    let rows = match rows {
        Ok(r) => r,
        Err(_) => {
            return json_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "멘션 후보를 불러오지 못했습니다.",
            );
        }
    };

    let perm_map = load_all_permissions_map(pool).await.unwrap_or_default();
    let mut candidates: Vec<Value> = Vec::new();
    for u in rows {
        let target_auth = AuthUser {
            id: u.id,
            role: u.role.clone(),
            team_id: u.team_id,
            is_active: u.is_active,
            reauth_fresh: false,
        };
        let t_perms = perm_map.get(&u.role).map(Vec::as_slice).unwrap_or(&[]);
        if decide_mention_target(Some(&target_auth), &auth_page, t_perms).0 {
            candidates.push(json!({
                "id": u.id,
                "username": u.username,
                "display_name": u.display_name,
            }));
            if candidates.len() >= 10 {
                break;
            }
        }
    }

    (StatusCode::OK, Json(json!({ "candidates": candidates }))).into_response()
}

#[derive(Deserialize)]
pub struct NotificationsListQuery {
    pub unread: Option<String>,
    pub limit: Option<i64>,
}

/// `GET /community/api/notifications` — Lists notifications for the current user with anon masking.
pub async fn notifications_list(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Query(query): Query<NotificationsListQuery>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.read",
        "GET /api/notifications",
        false,
        false,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let unread_only = matches!(query.unread.as_deref().map(str::trim), Some("1") | Some("true"));
    let limit = query.limit.unwrap_or(50).clamp(1, 50);
    let pool = state.db.pool();

    let unread_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*)::bigint FROM community.notifications \
          WHERE user_id = $1 AND read_at IS NULL AND retracted_at IS NULL",
    )
    .bind(session.user.id)
    .fetch_one(pool)
    .await
    .unwrap_or(0);

    if unread_only {
        return (StatusCode::OK, Json(json!({ "unread": unread_count }))).into_response();
    }

    #[derive(FromRow)]
    struct NotifRow {
        id: i64,
        kind: String,
        created_at: DateTime<Utc>,
        read_at: Option<DateTime<Utc>>,
        page_public_id: Option<Uuid>,
        comment_public_id: Option<Uuid>,
        actor_username: Option<String>,
        actor_display_name: Option<String>,
        page_id: Option<i64>,
        actor_id: Option<i64>,
        page_author_id: Option<i64>,
        moderation_note: Option<String>,
        alias_no: Option<i32>,
    }

    let sql = "SELECT n.id, n.kind, n.created_at, n.read_at, p.public_id AS page_public_id, \
                c.public_id AS comment_public_id, actor.username AS actor_username, actor.display_name AS actor_display_name, \
                n.page_id, n.actor_id, p.author_id AS page_author_id, \
                CASE WHEN n.kind = 'moderated' THEN ( \
                    SELECT r.resolution_note FROM community.reports r \
                     WHERE r.page_id = n.page_id AND r.comment_id IS NOT DISTINCT FROM n.comment_id AND r.status = 'hidden' \
                     ORDER BY r.resolved_at DESC, r.id DESC LIMIT 1 \
                ) END AS moderation_note, \
                aa.alias_no \
           FROM community.notifications n \
           LEFT JOIN public.users actor ON actor.id = n.actor_id \
           LEFT JOIN community.pages p ON p.id = n.page_id \
           LEFT JOIN community.comments c ON c.id = n.comment_id \
           LEFT JOIN community.anon_aliases aa ON aa.page_id = n.page_id AND aa.user_id = n.actor_id \
          WHERE n.user_id = $1 AND n.retracted_at IS NULL \
          ORDER BY n.created_at DESC, n.id DESC \
          LIMIT $2";

    let rows = match sqlx::query_as::<_, NotifRow>(sql)
        .bind(session.user.id)
        .bind(limit)
        .fetch_all(pool)
        .await
    {
        Ok(r) => r,
        Err(_) => {
            return json_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "알림을 불러오지 못했습니다.",
            );
        }
    };

    let perms = match load_user_permissions(pool, &session.user.role).await {
        Ok(p) => p,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };
    let auth_user = to_auth_user(&session.user);
    let mut pages_by_uuid: HashMap<Uuid, Option<PageRow>> = HashMap::new();
    for r in &rows {
        if let Some(pid) = r.page_public_id {
            if !pages_by_uuid.contains_key(&pid) {
                let row = community_page_row(pool, pid, &session.user).await.ok().flatten();
                pages_by_uuid.insert(pid, row);
            }
        }
    }

    let items: Vec<Value> = rows
        .into_iter()
        .map(|r| {
            let page_row = r
                .page_public_id
                .and_then(|pid| pages_by_uuid.get(&pid).and_then(|o| o.as_ref()));
            let page_ok = page_row
                .map(|pr| decide_mention_target(Some(&auth_user), &to_auth_page_row(pr), &perms).0)
                .unwrap_or(false);
            let page_json = if page_ok {
                page_row.map(|pr| {
                    json!({
                        "id": pr.public_id.to_string(),
                        "title": pr.title,
                    })
                })
            } else {
                None
            };

            let is_anon = page_row.map(community_page_is_anon).unwrap_or(false);
            let actor_json = if is_anon && r.kind != "moderated" {
                let is_writer = r.actor_id.is_some() && r.actor_id == r.page_author_id;
                let label = community_anon_label(is_writer, r.alias_no);
                json!({
                    "username": Value::Null,
                    "display_name": label,
                    "anon": true,
                    "is_me": r.actor_id == Some(session.user.id),
                })
            } else if r.kind == "moderated" {
                json!({
                    "username": Value::Null,
                    "display_name": "관리자",
                    "anon": true,
                    "is_me": false,
                })
            } else if let Some(u) = r.actor_username {
                if r.page_public_id.is_some() && !page_ok {
                    Value::Null
                } else {
                    json!({
                        "username": u,
                        "display_name": r.actor_display_name,
                    })
                }
            } else {
                Value::Null
            };

            let mut item = json!({
                "id": r.id,
                "kind": r.kind,
                "access": Value::Null,
                "at": r.created_at.to_rfc3339(),
                "read": r.read_at.is_some(),
                "page": page_json,
                "automation_status": r.page_id.is_none() && matches!(r.kind.as_str(), "automation_denied" | "automation_disabled"),
                "comment_id": if page_ok { r.comment_public_id.map(|u| u.to_string()) } else { None },
                "actor": actor_json,
            });
            if r.kind == "moderated" {
                if let Some(obj) = item.as_object_mut() {
                    obj.insert(
                        "moderation_note".to_string(),
                        if page_ok {
                            r.moderation_note.map(Value::String).unwrap_or(Value::Null)
                        } else {
                            Value::Null
                        },
                    );
                }
            }
            item
        })
        .collect();

    (
        StatusCode::OK,
        Json(json!({
            "notifications": items,
            "unread": unread_count,
        })),
    )
        .into_response()
}

/// `POST /community/api/notifications/read` — Marks selected or all notifications as read.
pub async fn notifications_read(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    body: Result<Json<Value>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.read",
        "POST /api/notifications/read",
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

    let pool = state.db.pool();
    let mark_all = obj.get("all").and_then(Value::as_bool).unwrap_or(false);

    let changed = if mark_all {
        match sqlx::query(
            "UPDATE community.notifications \
                SET read_at = COALESCE(read_at, now()) \
              WHERE user_id = $1 AND read_at IS NULL",
        )
        .bind(session.user.id)
        .execute(pool)
        .await
        {
            Ok(res) => res.rows_affected(),
            Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "읽음 처리하지 못했습니다."),
        }
    } else {
        let mut ids: Vec<i64> = Vec::new();
        if let Some(id) = obj
            .get("id")
            .and_then(|v| v.as_i64().or_else(|| v.as_str().and_then(parse_pos_num)))
        {
            if id > 0 {
                ids.push(id);
            }
        }
        if let Some(arr) = obj.get("ids").and_then(Value::as_array) {
            for item in arr {
                if let Some(id) = item
                    .as_i64()
                    .or_else(|| item.as_str().and_then(parse_pos_num))
                {
                    if id > 0 && !ids.contains(&id) {
                        ids.push(id);
                    }
                }
            }
        }
        if ids.is_empty() || ids.len() > 50 {
            return bad_req("읽음 처리할 알림 ID 또는 all=true가 필요합니다.");
        }
        match sqlx::query(
            "UPDATE community.notifications \
                SET read_at = COALESCE(read_at, now()) \
              WHERE user_id = $1 AND id = ANY($2) AND read_at IS NULL",
        )
        .bind(session.user.id)
        .bind(&ids)
        .execute(pool)
        .await
        {
            Ok(res) => res.rows_affected(),
            Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "읽음 처리하지 못했습니다."),
        }
    };

    let unread_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*)::bigint FROM community.notifications \
          WHERE user_id = $1 AND read_at IS NULL AND retracted_at IS NULL",
    )
    .bind(session.user.id)
    .fetch_one(pool)
    .await
    .unwrap_or(0);

    (
        StatusCode::OK,
        Json(json!({
            "changed": changed,
            "unread_count": unread_count,
        })),
    )
        .into_response()
}

/// `GET /community/api/pages/{id}/reads` — Returns notice read receipts (admin or author).
pub async fn page_reads(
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
        "GET /api/pages/{id}/reads",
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
        return json_err(StatusCode::NOT_FOUND, "페이지를 찾을 수 없습니다.");
    };

    let pool = state.db.pool();
    let page = match community_page_row(pool, public_id, &session.user).await {
        Ok(Some(p)) => p,
        Ok(None) => return json_err(StatusCode::NOT_FOUND, "페이지를 찾을 수 없습니다."),
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let auth_user = to_auth_user(&session.user);
    let auth_page = to_auth_page_row(&page);
    let (ok, reason) = decide_reads_view(&auth_user, &auth_page);
    if !ok {
        audit_community(
            &state,
            &ctx,
            Some(&session.user),
            "page.reads",
            Some("page"),
            Some(page.id),
            Some(&target_title_30(&page.title)),
            "deny",
            Some(reason),
            Some(&json!({ "public_id": public_id.to_string() })),
            "페이지 읽은 사람 열람 거부",
        )
        .await;
        return json_err(StatusCode::FORBIDDEN, authz_error_message(reason));
    }

    #[derive(FromRow)]
    struct ReadRow {
        user_id: i64,
        username: String,
        display_name: Option<String>,
        read_at: DateTime<Utc>,
    }
    let rows = match sqlx::query_as::<_, ReadRow>(
        "SELECT r.user_id, u.username, u.display_name, r.read_at \
           FROM community.page_reads r \
           JOIN public.users u ON u.id = r.user_id \
          WHERE r.page_id = $1 \
          ORDER BY r.read_at DESC \
          LIMIT 200",
    )
    .bind(page.id)
    .fetch_all(pool)
    .await
    {
        Ok(r) => r,
        Err(_) => {
            return json_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "읽음 기록을 불러오지 못했습니다.",
            );
        }
    };

    let reads: Vec<Value> = rows
        .into_iter()
        .map(|r| {
            json!({
                "user_id": r.user_id,
                "username": r.username,
                "display_name": r.display_name.unwrap_or_else(|| r.username.clone()),
                "read_at": r.read_at.to_rfc3339(),
            })
        })
        .collect();

    if can_admin(&session.user.role) && page.author_id != Some(session.user.id) {
        audit_community(
            &state,
            &ctx,
            Some(&session.user),
            "page.reads",
            Some("page"),
            Some(page.id),
            Some(&target_title_30(&page.title)),
            "allow",
            None,
            Some(&json!({ "public_id": public_id.to_string(), "count": reads.len() })),
            "페이지 읽은 사람 조회",
        )
        .await;
    }

    (
        StatusCode::OK,
        Json(json!({
            "reads": reads,
            "count": reads.len(),
        })),
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_unique_page_and_task_uuids_from_comment_links() {
        let proj = "bb590727-c696-44d9-b23c-79226d2dfc67";
        let task1 = "ef45dddb-8f32-44fa-94cc-9a8465490f53";
        let task2 = "5bb19f12-4c28-46f2-9aad-9d2b3a9322d0";
        let doc = "11111111-2222-3333-4444-555555555555";
        let body = format!(
            "연관: https://moa.qaredi.com/community/p/{proj}?task={task1}&focus=comments\n\
             참고: /community/p/{proj}?task={task2}에서 이어서 확인하고 /community/p/{doc}. \
             중복: https://moa.qaredi.com/community/p/{task1} 잘못된: /community/p/{doc}abc /community/p/not-a-uuid"
        );
        let got = community_linked_uuids_in(&body);
        assert_eq!(
            got,
            vec![
                Uuid::parse_str(proj).unwrap(),
                Uuid::parse_str(task1).unwrap(),
                Uuid::parse_str(task2).unwrap(),
                Uuid::parse_str(doc).unwrap(),
            ]
        );
    }
}

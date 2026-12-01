use std::collections::{HashMap, HashSet};

use axum::extract::{Extension, Path as AxumPath, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use chrono::{DateTime, Utc};
use serde_json::{json, Map, Value};
use sqlx::{PgPool, Postgres, QueryBuilder};
use uuid::Uuid;

use moa_core::authz::{can_community_write, PermissionSpec};
use moa_core::search_text::index_text;
use moa_core::RequestContext;
use moa_db::models::UserRow;

use crate::anon::{
    community_anon_audit_detail, community_anon_label, community_anon_label_map,
    community_anon_scrub, community_page_is_anon,
};
use crate::authz::{self, AuthUser};
use crate::context::{
    audit_community, bad_req, json_err, parse_pos_num, parse_uuid_str, require_community,
    CommunityState,
};
use crate::doc;
use crate::shared_sql::{
    community_attachment_refs_ok, community_authz, community_buttons_ok, community_check_changes,
    community_embed_hosts_allowed, community_file_refs_ok, community_file_refs_private_readable,
    community_insert_check_events, community_insert_property_event, community_insert_snapshot,
    community_link_titles, community_next_position, community_page_row, community_page_row_nodoc,
    community_page_row_sql, community_page_tags, community_palette_names,
    community_rewrite_derived, community_space_row, community_visible_pages_where,
    doc as shared_doc, effective_share_viewer_id, load_user_permissions, push_share_rank_join,
    PageRow, SpaceRow,
};

const COMMUNITY_DOC_STAGE: i32 = 10;
const VERSIONS_LIMIT: i64 = 50;
const HISTORY_LIMIT: i64 = 200;
const TRASH_LIMIT: i64 = 200;

fn target_title(title: &str) -> String {
    title.chars().take(30).collect()
}

fn person_label(display_name: Option<&str>, username: &str) -> String {
    match display_name.map(str::trim).filter(|s| !s.is_empty()) {
        Some(dn) => format!("{dn} ({username})"),
        None => username.to_string(),
    }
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

struct HistoryGate {
    row: PageRow,
    may_change: bool,
    change_code: &'static str,
    since: Option<DateTime<Utc>>,
}

async fn run_history_gate(
    state: &CommunityState,
    ctx: &RequestContext,
    actor: &UserRow,
    public_id: Uuid,
) -> Result<HistoryGate, Response> {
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
            return Err(json_err(StatusCode::FORBIDDEN, authz::MSG_FORBIDDEN));
        }
        tracing::warn!(request_id = %ctx.request_id, code = read_code, "community page.read deny (history)");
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

    let (may_change, change_code) = community_authz::decide_page_change(actor, &row);
    let since = if read_code == authz::CODE_BOARD
        && row.space_kind == "personal"
        && row.visibility == "published"
    {
        row.published_at
    } else {
        None
    };

    Ok(HistoryGate {
        row,
        may_change,
        change_code,
        since,
    })
}

fn parse_restore_source(summary: Option<&str>) -> Option<i32> {
    let rest = summary?.strip_prefix("restore from v")?;
    if rest.is_empty() || rest.len() > 9 || !rest.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    rest.parse::<i32>().ok()
}

async fn load_suggestion_versions(
    pool: &PgPool,
    page_id: i64,
    since: Option<DateTime<Utc>>,
) -> Result<HashMap<i32, Value>, sqlx::Error> {
    #[derive(sqlx::FromRow)]
    struct SugVerRow {
        applied_version: Option<i32>,
        public_id: Uuid,
        decided_at: Option<DateTime<Utc>>,
        author_name: String,
        author_display: Option<String>,
        decided_name: String,
        decided_display: Option<String>,
    }
    let rows = sqlx::query_as::<_, SugVerRow>(
        "SELECT s.applied_version, s.public_id, s.decided_at, \
                a.username AS author_name, a.display_name AS author_display, \
                d.username AS decided_name, d.display_name AS decided_display \
           FROM community.page_suggestions s \
           JOIN public.users a ON a.id = s.author_id \
           JOIN public.users d ON d.id = s.decided_by \
          WHERE s.page_id = $1 AND s.status = 'accepted' \
            AND s.decided_at >= COALESCE($2, '-infinity'::timestamptz) \
          ORDER BY s.applied_version DESC LIMIT 100",
    )
    .bind(page_id)
    .bind(since)
    .fetch_all(pool)
    .await?;

    let mut out = HashMap::new();
    for r in rows {
        if let Some(ver) = r.applied_version {
            out.insert(
                ver,
                json!({
                    "id": r.public_id.to_string(),
                    "version": ver,
                    "at": r.decided_at,
                    "author": {
                        "username": r.author_name,
                        "display_name": r.author_display,
                    },
                    "accepted_by": {
                        "username": r.decided_name,
                        "display_name": r.decided_display,
                    },
                }),
            );
        }
    }
    Ok(out)
}

async fn form_identity_hidden(pool: &PgPool, viewer: &UserRow, row: &PageRow) -> bool {
    if row.form_anonymous != Some(true) {
        return false;
    }
    let Some(db_page_uuid) = row.db_row_page_public_id else {
        return true;
    };
    let Ok(Some(db_page)) = community_page_row_nodoc(pool, db_page_uuid, viewer).await else {
        return true;
    };
    let auth_u = AuthUser::from(viewer);
    let auth_db = to_authz_page(&db_page);
    !authz::can_see_form_identity(&auth_u, &auth_db)
}

fn form_redact_metadata(val: Value) -> Value {
    const REDACT_KEYS: &[&str] = &[
        "by",
        "by_display_name",
        "author",
        "author_id",
        "author_name",
        "author_display_name",
        "last_edited_by",
        "last_edited_by_name",
        "last_edited_by_display_name",
        "writer",
        "accepted_by",
        "decided_by",
        "actor",
        "actor_id",
        "actor_name",
        "actor_display_name",
        "editors",
    ];
    const SKIP_KEYS: &[&str] = &["doc", "values", "properties", "mention_labels"];
    match val {
        Value::Array(arr) => Value::Array(arr.into_iter().map(form_redact_metadata).collect()),
        Value::Object(map) => {
            let mut out = Map::with_capacity(map.len());
            for (k, v) in map {
                if REDACT_KEYS.contains(&k.as_str()) {
                    if k == "editors" {
                        out.insert(k, Value::Array(Vec::new()));
                    } else if k == "by" {
                        out.insert(k, Value::String("익명 응답".to_string()));
                    } else {
                        out.insert(k, Value::Null);
                    }
                } else if (v.is_array() || v.is_object()) && !SKIP_KEYS.contains(&k.as_str()) {
                    out.insert(k, form_redact_metadata(v));
                } else {
                    out.insert(k, v);
                }
            }
            Value::Object(out)
        }
        other => other,
    }
}

async fn load_mention_labels_map(
    pool: &PgPool,
    mentions: &[doc::MentionRef],
    viewer: &UserRow,
) -> Result<Value, sqlx::Error> {
    let mut user_ids = Vec::new();
    let mut page_uuids = Vec::new();
    for m in mentions.iter().take(doc::MENTIONS_MAX) {
        match (m.kind.as_str(), &m.id) {
            ("user", doc::MentionId::User(uid)) if doc::is_mention_user_id(*uid) => {
                if !user_ids.contains(uid) {
                    user_ids.push(*uid);
                }
            }
            ("page", doc::MentionId::Text(pid)) if doc::is_mention_page_id(pid) => {
                if let Some(u) = parse_uuid_str(pid) {
                    if !page_uuids.contains(&u) {
                        page_uuids.push(u);
                    }
                }
            }
            _ => {}
        }
    }

    let mut out = Map::new();
    if !user_ids.is_empty() && can_community_write(&viewer.role) {
        #[derive(sqlx::FromRow)]
        struct URow {
            id: i64,
            username: String,
            display_name: Option<String>,
            role: String,
        }
        let rows = sqlx::query_as::<_, URow>(
            "SELECT id, username, display_name, role \
               FROM public.users \
              WHERE id = ANY($1) AND is_active = true",
        )
        .bind(&user_ids)
        .fetch_all(pool)
        .await?;
        for r in rows {
            if can_community_write(&r.role) {
                out.insert(
                    format!("user:{}", r.id),
                    json!({ "label": person_label(r.display_name.as_deref(), &r.username) }),
                );
            }
        }
    }

    let link_titles = community_link_titles(pool, &page_uuids, viewer).await?;
    for (pid, t) in link_titles {
        out.insert(
            format!("page:{pid}"),
            json!({ "label": t.title, "icon": t.icon }),
        );
    }

    Ok(Value::Object(out))
}

fn ensure_empty_json_body(body: Option<Json<Value>>) -> Result<(), Response> {
    match body {
        None => Ok(()),
        Some(Json(Value::Object(map))) if map.is_empty() => Ok(()),
        Some(Json(Value::Array(arr))) if arr.is_empty() => Ok(()),
        _ => Err(bad_req("요청 본문이 올바르지 않습니다")),
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// 1. versions_list (GET /api/pages/{id}/versions)
// ─────────────────────────────────────────────────────────────────────────────

/// Lists the latest 50 snapshots (plus current version) of a page (`GET /api/pages/{id}/versions`).
pub async fn versions_list(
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
        "GET /api/pages/{id}/versions",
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
    let gate = match run_history_gate(&state, &ctx, &session.user, public_id).await {
        Ok(g) => g,
        Err(resp) => return resp,
    };
    let row = gate.row;
    let pool = state.db.pool();

    #[derive(sqlx::FromRow)]
    struct VerRow {
        version: i32,
        title: String,
        edited_at: DateTime<Utc>,
        summary: Option<String>,
        edited_by_name: String,
        edited_by_display_name: Option<String>,
        edited_by: i64,
        block_count: i32,
    }

    let rows = match sqlx::query_as::<_, VerRow>(
        "SELECT v.version, v.title, v.edited_at, v.summary, \
                u.username AS edited_by_name, u.display_name AS edited_by_display_name, \
                v.edited_by, \
                CASE WHEN jsonb_typeof(v.doc -> 'blocks') = 'array' \
                     THEN jsonb_array_length(v.doc -> 'blocks')::int ELSE 0 END AS block_count \
           FROM community.page_versions v \
           JOIN public.users u ON u.id = v.edited_by \
          WHERE v.page_id = $1 \
            AND v.edited_at >= COALESCE($2, '-infinity'::timestamptz) \
          ORDER BY v.version DESC \
          LIMIT $3",
    )
    .bind(row.id)
    .bind(gate.since)
    .bind(VERSIONS_LIMIT)
    .fetch_all(pool)
    .await
    {
        Ok(r) => r,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let mut restored_into: HashMap<i32, i32> = HashMap::new();
    for r in &rows {
        if let Some(from) = parse_restore_source(r.summary.as_deref()) {
            restored_into.insert(r.version + 1, from);
        }
    }

    let sug_versions = match load_suggestion_versions(pool, row.id, gate.since).await {
        Ok(m) => m,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let mut versions = Vec::with_capacity(rows.len() + 1);
    let mut by_ids = Vec::with_capacity(rows.len() + 1);

    by_ids.push(row.last_edited_by.unwrap_or(0));
    versions.push(json!({
        "version": row.doc_version,
        "is_current": true,
        "title": row.title,
        "by": row.editor_username.as_deref().unwrap_or(""),
        "by_display_name": row.editor_display_name,
        "at": row.updated_at,
        "block_count": row.block_count,
        "restored_from": restored_into.get(&row.doc_version).copied(),
        "suggestion": sug_versions.get(&row.doc_version).cloned().unwrap_or(Value::Null),
    }));

    for r in &rows {
        by_ids.push(r.edited_by);
        versions.push(json!({
            "version": r.version,
            "is_current": false,
            "title": r.title,
            "by": r.edited_by_name,
            "by_display_name": r.edited_by_display_name,
            "at": r.edited_at,
            "block_count": r.block_count,
            "restored_from": restored_into.get(&r.version).copied(),
            "suggestion": sug_versions.get(&r.version).cloned().unwrap_or(Value::Null),
        }));
    }

    let total = versions.len();
    let mut payload = json!({
        "page": {
            "id": row.public_id.to_string(),
            "title": row.title,
            "doc_version": row.doc_version,
        },
        "versions": versions,
        "total": total,
        "limit": VERSIONS_LIMIT,
        "can_edit": gate.may_change && can_community_write(&session.user.role),
    });

    let auth_row = to_authz_page(&row);
    if community_page_is_anon(&auth_row) {
        let author_id = row.author_id.unwrap_or(0);
        let labels = match community_anon_label_map(pool, row.id, author_id, &by_ids).await {
            Ok(l) => l,
            Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
        };
        if let Some(arr) = payload.get_mut("versions").and_then(Value::as_array_mut) {
            for (i, item) in arr.iter_mut().enumerate() {
                let by_id = by_ids.get(i).copied().unwrap_or(0);
                let label = labels
                    .get(&by_id)
                    .cloned()
                    .unwrap_or_else(|| community_anon_label(by_id == author_id, None));
                if let Some(obj) = item.as_object_mut() {
                    obj.insert("by".to_string(), Value::String(label.clone()));
                    obj.insert("by_display_name".to_string(), Value::String(label));
                    obj.insert("by_is_me".to_string(), Value::Bool(by_id == session.user.id));
                    obj.insert("suggestion".to_string(), Value::Null);
                }
            }
        }
        payload = community_anon_scrub(payload);
    }

    if form_identity_hidden(pool, &session.user, &row).await {
        payload = form_redact_metadata(payload);
    }

    (StatusCode::OK, Json(payload)).into_response()
}

// ─────────────────────────────────────────────────────────────────────────────
// 2. version_get (GET /api/pages/{id}/versions/{num})
// ─────────────────────────────────────────────────────────────────────────────

/// Returns a single version snapshot's full document JSON (`GET /api/pages/{id}/versions/{num}`).
pub async fn version_get(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath((id_str, num_str)): AxumPath<(String, String)>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.read",
        "GET /api/pages/{id}/versions/{num}",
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
    let Some(want) = parse_pos_num(&num_str).and_then(|v| i32::try_from(v).ok()) else {
        return json_err(StatusCode::NOT_FOUND, authz::MSG_NOT_FOUND);
    };
    let gate = match run_history_gate(&state, &ctx, &session.user, public_id).await {
        Ok(g) => g,
        Err(resp) => return resp,
    };
    let row = gate.row;
    let pool = state.db.pool();
    let auth_row = to_authz_page(&row);

    let (by_id, mut payload) = if want == row.doc_version {
        let Some(doc_val) = row.doc.clone().filter(Value::is_object) else {
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "저장된 본문을 읽을 수 없습니다");
        };
        let extracted = doc::extract(&doc_val);
        let mention_labels = match load_mention_labels_map(pool, &extracted.mentions, &session.user).await {
            Ok(m) => m,
            Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
        };
        let p = json!({
            "version": {
                "version": want,
                "is_current": true,
                "title": row.title,
                "by": row.editor_username.as_deref().unwrap_or(""),
                "by_display_name": row.editor_display_name,
                "at": row.updated_at,
                "doc": doc_val,
                "block_count": row.block_count,
            },
            "mention_labels": mention_labels,
        });
        (row.last_edited_by.unwrap_or(0), p)
    } else {
        #[derive(sqlx::FromRow)]
        struct OldVerRow {
            version: i32,
            title: String,
            doc: Value,
            edited_at: DateTime<Utc>,
            edited_by: i64,
            edited_by_name: String,
            edited_by_display_name: Option<String>,
        }
        let found = match sqlx::query_as::<_, OldVerRow>(
            "SELECT v.version, v.title, v.doc, v.edited_at, v.edited_by, \
                    u.username AS edited_by_name, u.display_name AS edited_by_display_name \
               FROM community.page_versions v \
               JOIN public.users u ON u.id = v.edited_by \
              WHERE v.page_id = $1 AND v.version = $2 \
                AND v.edited_at >= COALESCE($3, '-infinity'::timestamptz)",
        )
        .bind(row.id)
        .bind(want)
        .bind(gate.since)
        .fetch_optional(pool)
        .await
        {
            Ok(Some(r)) => r,
            Ok(None) => return json_err(StatusCode::NOT_FOUND, authz::MSG_NOT_FOUND),
            Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
        };

        if !found.doc.is_object() {
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "저장된 본문을 읽을 수 없습니다");
        }
        let block_count = found
            .doc
            .get("blocks")
            .and_then(Value::as_array)
            .map_or(0, Vec::len);
        let extracted = doc::extract(&found.doc);
        let mention_labels = match load_mention_labels_map(pool, &extracted.mentions, &session.user).await {
            Ok(m) => m,
            Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
        };
        let p = json!({
            "version": {
                "version": found.version,
                "is_current": false,
                "title": found.title,
                "by": found.edited_by_name,
                "by_display_name": found.edited_by_display_name,
                "at": found.edited_at,
                "doc": found.doc,
                "block_count": block_count,
            },
            "mention_labels": mention_labels,
        });
        (found.edited_by, p)
    };

    if community_page_is_anon(&auth_row) {
        let author_id = row.author_id.unwrap_or(0);
        let labels = match community_anon_label_map(pool, row.id, author_id, &[by_id]).await {
            Ok(l) => l,
            Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
        };
        let label = labels
            .get(&by_id)
            .cloned()
            .unwrap_or_else(|| community_anon_label(by_id == author_id, None));
        if let Some(vobj) = payload.get_mut("version").and_then(Value::as_object_mut) {
            vobj.insert("by".to_string(), Value::String(label.clone()));
            vobj.insert("by_display_name".to_string(), Value::String(label));
            vobj.insert("by_is_me".to_string(), Value::Bool(by_id == session.user.id));
        }
        payload = community_anon_scrub(payload);
    }

    if form_identity_hidden(pool, &session.user, &row).await {
        payload = form_redact_metadata(payload);
    }

    (StatusCode::OK, Json(payload)).into_response()
}

// ─────────────────────────────────────────────────────────────────────────────
// 3. version_restore (POST /api/pages/{id}/versions/{num}/restore)
// ─────────────────────────────────────────────────────────────────────────────

async fn restore_file_refs_ok(
    pool: &PgPool,
    actor: &UserRow,
    perms: &[PermissionSpec],
    row: &PageRow,
    added_files: &[Uuid],
) -> Result<bool, sqlx::Error> {
    if added_files.is_empty() {
        return Ok(true);
    }
    let board_row: Option<SpaceRow> = if row.space_kind == "board" {
        community_space_row(pool, row.space_id).await?
    } else if row.visibility == "published" {
        match row.published_board_id {
            Some(bid) => community_space_row(pool, bid).await?,
            None => None,
        }
    } else {
        None
    };

    let target_vis = if row.space_kind == "team" {
        "team"
    } else {
        community_authz::base_visibility(row).unwrap_or("private")
    };
    let owner_tid = if row.space_kind == "team" {
        row.space_team_id
    } else {
        row.owner_team_id
    };

    if row.space_kind == "personal" && target_vis == "private" && board_row.is_none() {
        let (ok, _) =
            community_file_refs_private_readable(pool, added_files, actor, perms).await?;
        Ok(ok)
    } else {
        let (ok, _) =
            community_file_refs_ok(pool, added_files, target_vis, owner_tid, board_row.as_ref())
                .await?;
        Ok(ok)
    }
}

/// Copies a historical version forward as a new current version (`POST /api/pages/{id}/versions/{num}/restore`).
pub async fn version_restore(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath((id_str, num_str)): AxumPath<(String, String)>,
    body: Option<Json<Value>>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.write",
        "POST /api/pages/{id}/versions/{num}/restore",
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

    let Some(public_id) = parse_uuid_str(&id_str) else {
        return json_err(StatusCode::NOT_FOUND, authz::MSG_NOT_FOUND);
    };
    let Some(want) = parse_pos_num(&num_str).and_then(|v| i32::try_from(v).ok()) else {
        return json_err(StatusCode::NOT_FOUND, authz::MSG_NOT_FOUND);
    };

    let gate = match run_history_gate(&state, &ctx, &session.user, public_id).await {
        Ok(g) => g,
        Err(resp) => return resp,
    };
    let row = gate.row;
    let page_id = row.id;
    let page_title = target_title(&row.title);
    let current_version = row.doc_version;

    if !gate.may_change {
        if gate.change_code == authz::CODE_NOT_OWNER {
            let det = json!({ "page_title": page_title, "restored_from": want });
            audit_community(
                &state,
                &ctx,
                Some(&session.user),
                "page.restore_version",
                Some("page"),
                Some(page_id),
                Some(&page_title),
                "deny",
                Some(authz::CODE_NOT_OWNER),
                Some(&det),
                "버전 되돌리기 권한 거부",
            )
            .await;
        } else {
            tracing::warn!(request_id = %ctx.request_id, code = gate.change_code, "community page.restore_version deny");
        }
        return json_err(StatusCode::FORBIDDEN, authz::MSG_FORBIDDEN);
    }

    if want == current_version {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "이미 지금 판입니다", "reason": "already_current" })),
        )
            .into_response();
    }

    let pool = state.db.pool();
    #[derive(sqlx::FromRow)]
    struct OldSnap {
        title: String,
        doc: Value,
    }
    let old = match sqlx::query_as::<_, OldSnap>(
        "SELECT title, doc FROM community.page_versions WHERE page_id = $1 AND version = $2",
    )
    .bind(page_id)
    .bind(want)
    .fetch_optional(pool)
    .await
    {
        Ok(Some(o)) => o,
        Ok(None) => return json_err(StatusCode::NOT_FOUND, authz::MSG_NOT_FOUND),
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    if !old.doc.is_object() {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "저장된 본문을 읽을 수 없습니다");
    }
    let empty_doc = shared_doc::empty_doc();
    let current_doc = row.doc.as_ref().unwrap_or(&empty_doc);
    if !current_doc.is_object() {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "저장된 본문을 읽을 수 없습니다");
    }

    let check = doc::validate_doc(&old.doc, COMMUNITY_DOC_STAGE);
    if !check.ok {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": "그 판은 지금 규칙으로 되살릴 수 없습니다",
                "reason": "invalid_doc",
                "errors": check.errors,
            })),
        )
            .into_response();
    }

    let old_extract = shared_doc::extract_doc(&old.doc);
    let cur_extract = shared_doc::extract_doc(current_doc);

    let perms = match load_user_permissions(pool, &session.user.role).await {
        Ok(p) => p,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let cur_files: HashSet<Uuid> = cur_extract.tbox_file_refs.iter().copied().collect();
    let added_files: Vec<Uuid> = old_extract
        .tbox_file_refs
        .iter()
        .copied()
        .filter(|u| !cur_files.contains(u))
        .collect();
    match restore_file_refs_ok(pool, &session.user, &perms, &row, &added_files).await {
        Ok(true) => {}
        Ok(false) => {
            let det = json!({ "page_title": page_title, "restored_from": want });
            audit_community(
                &state,
                &ctx,
                Some(&session.user),
                "page.restore_version",
                Some("page"),
                Some(page_id),
                Some(&page_title),
                "deny",
                Some("file_ref"),
                Some(&det),
                "버전 되돌리기 파일 참조 거부",
            )
            .await;
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": "그 판에는 지금 붙일 수 없는 파일이 있습니다", "reason": "file_ref" })),
            )
                .into_response();
        }
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    }

    let cur_atts: HashSet<Uuid> = cur_extract.attachment_refs.iter().copied().collect();
    let added_atts: Vec<Uuid> = old_extract
        .attachment_refs
        .iter()
        .copied()
        .filter(|u| !cur_atts.contains(u))
        .collect();
    if !added_atts.is_empty() {
        match community_attachment_refs_ok(pool, &added_atts, page_id).await {
            Ok(true) => {}
            Ok(false) => {
                let det = json!({
                    "page_title": page_title,
                    "restored_from": want,
                    "cause": "bad_attachment_ref",
                });
                audit_community(
                    &state,
                    &ctx,
                    Some(&session.user),
                    "page.restore_version",
                    Some("page"),
                    Some(page_id),
                    Some(&page_title),
                    "deny",
                    Some("file_ref"),
                    Some(&det),
                    "버전 되돌리기 첨부 참조 거부",
                )
                .await;
                return (
                    StatusCode::BAD_REQUEST,
                    Json(json!({
                        "error": "이 문서에 올린 첨부만 본문에 넣을 수 있습니다. 다른 문서의 첨부는 그 문서에서 내려받아 이 문서에서 다시 올리세요",
                        "reason": "bad_attachment_ref",
                    })),
                )
                    .into_response();
            }
            Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
        }
    }

    let cur_embeds: HashSet<&str> = cur_extract.embed_hosts.iter().map(String::as_str).collect();
    let added_embeds: Vec<&str> = old_extract
        .embed_hosts
        .iter()
        .map(String::as_str)
        .filter(|h| !cur_embeds.contains(h))
        .collect();
    if !added_embeds.is_empty() {
        let allowed: HashSet<String> = match community_embed_hosts_allowed(pool).await {
            Ok(v) => v.into_iter().collect(),
            Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
        };
        if added_embeds.iter().any(|h| !allowed.contains(*h)) {
            let det = json!({ "page_title": page_title, "restored_from": want });
            audit_community(
                &state,
                &ctx,
                Some(&session.user),
                "page.restore_version",
                Some("page"),
                Some(page_id),
                Some(&page_title),
                "deny",
                Some("embed_not_allowed"),
                Some(&det),
                "버전 되돌리기 임베드 거부",
            )
            .await;
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": "허용되지 않은 임베드 주소가 포함되어 있습니다", "reason": "embed_not_allowed" })),
            )
                .into_response();
        }
    }

    let cur_palettes: HashSet<&str> = cur_extract.palette_names.iter().map(String::as_str).collect();
    let added_palettes: Vec<&str> = old_extract
        .palette_names
        .iter()
        .map(String::as_str)
        .filter(|p| !cur_palettes.contains(p))
        .collect();
    if !added_palettes.is_empty() {
        let valid: HashSet<String> = match community_palette_names(pool).await {
            Ok(v) => v.into_iter().collect(),
            Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
        };
        if added_palettes.iter().any(|p| !valid.contains(*p)) {
            let det = json!({ "page_title": page_title, "restored_from": want });
            audit_community(
                &state,
                &ctx,
                Some(&session.user),
                "page.restore_version",
                Some("page"),
                Some(page_id),
                Some(&page_title),
                "deny",
                Some("palette_not_found"),
                Some(&det),
                "버전 되돌리기 팔레트 거부",
            )
            .await;
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": "등록되지 않은 팔레트 색상이 포함되어 있습니다", "reason": "palette_not_found" })),
            )
                .into_response();
        }
    }

    let cur_btns: HashSet<Uuid> = cur_extract.button_ids.iter().copied().collect();
    let added_btns: Vec<Uuid> = old_extract
        .button_ids
        .iter()
        .copied()
        .filter(|b| !cur_btns.contains(b))
        .collect();
    if !added_btns.is_empty() {
        match community_buttons_ok(pool, &added_btns, page_id).await {
            Ok(true) => {}
            Ok(false) => {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(json!({ "error": "요청이 올바르지 않습니다", "reason": "button_not_allowed" })),
                )
                    .into_response();
            }
            Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
        }
    }

    let new_version = current_version + 1;
    let block_count = old_extract.block_count as i32;
    let check_changes = community_check_changes(&cur_extract.todo_states, &old_extract.todo_states);
    let summary_str = format!("restore from v{want}");

    let mut tx = match pool.begin().await {
        Ok(t) => t,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    if sqlx::query("SELECT 1 FROM community.pages WHERE id = $1 FOR NO KEY UPDATE")
        .bind(page_id)
        .execute(&mut *tx)
        .await
        .is_err()
    {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    let tags_now = match community_page_tags(pool, page_id).await {
        Ok(t) => t,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };
    let tags_joined = tags_now.join(" ");
    let (tsv_input, _) =
        index_text(&[&old.title, &old_extract.plain_text, &tags_joined]);

    if community_insert_snapshot(
        &mut tx,
        page_id,
        current_version,
        &row.title,
        current_doc,
        row.last_edited_by.unwrap_or(session.user.id),
        Some(&summary_str),
    )
    .await
    .is_err()
    {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    let updated = match sqlx::query(
        "UPDATE community.pages \
            SET title = $1, doc = $2, doc_version = $3, plain_text = $4, \
                search_tsv = strip(to_tsvector('simple', $5)), block_count = $6, \
                updated_at = now(), last_edited_by = $7 \
          WHERE id = $8 AND doc_version = $9 AND deleted_at IS NULL",
    )
    .bind(&old.title)
    .bind(&old.doc)
    .bind(new_version)
    .bind(&old_extract.plain_text)
    .bind(&tsv_input)
    .bind(block_count)
    .bind(session.user.id)
    .bind(page_id)
    .bind(current_version)
    .execute(&mut *tx)
    .await
    {
        Ok(r) => r,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    if updated.rows_affected() != 1 {
        let _ = tx.rollback().await;
        let fresh = community_page_row(pool, public_id, &session.user).await.ok().flatten();
        let cur_v = fresh.map_or(current_version, |r| r.doc_version);
        return (
            StatusCode::CONFLICT,
            Json(json!({
                "error": "다른 곳에서 먼저 저장되었습니다",
                "current_version": cur_v,
            })),
        )
            .into_response();
    }

    if community_rewrite_derived(
        &mut tx,
        page_id,
        &old_extract.block_rows,
        &old_extract.link_refs,
    )
    .await
    .is_err()
    {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    if !check_changes.is_empty()
        && community_insert_check_events(&mut tx, page_id, session.user.id, &check_changes)
            .await
            .is_err()
    {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    if tx.commit().await.is_err() {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    let restored_title = target_title(&old.title);
    let mut det = Map::new();
    det.insert("granted_by".to_string(), json!(gate.change_code));
    det.insert("page_title".to_string(), json!(restored_title));
    det.insert("restored_from".to_string(), json!(want));
    det.insert("doc_version".to_string(), json!(new_version));
    det.insert("block_count".to_string(), json!(block_count));
    let auth_row = to_authz_page(&row);
    let det_val = Value::Object(community_anon_audit_detail(&auth_row, det));

    audit_community(
        &state,
        &ctx,
        Some(&session.user),
        "page.restore_version",
        Some("page"),
        Some(page_id),
        Some(&restored_title),
        "allow",
        Some(gate.change_code),
        Some(&det_val),
        "페이지 버전 되돌리기",
    )
    .await;

    (
        StatusCode::OK,
        Json(json!({
            "page": {
                "id": public_id.to_string(),
                "title": old.title,
                "doc_version": new_version,
                "block_count": block_count,
            },
            "restored_from": want,
        })),
    )
        .into_response()
}

// ─────────────────────────────────────────────────────────────────────────────
// 4. history (GET /api/pages/{id}/history)
// ─────────────────────────────────────────────────────────────────────────────

/// Lists chronological page version, checklist, property, and handover history (`GET /api/pages/{id}/history`).
pub async fn history(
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
        "GET /api/pages/{id}/history",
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
    let gate = match run_history_gate(&state, &ctx, &session.user, public_id).await {
        Ok(g) => g,
        Err(resp) => return resp,
    };
    let row = gate.row;
    let pool = state.db.pool();

    #[derive(sqlx::FromRow)]
    struct HistRow {
        kind: String,
        version: Option<i32>,
        title: Option<String>,
        at: DateTime<Utc>,
        by_name: String,
        by_display: Option<String>,
        block_id: Option<Uuid>,
        checked: Option<bool>,
        summary: Option<String>,
        block_count: Option<i32>,
        prop: Option<String>,
        from_value: Option<String>,
        to_value: Option<String>,
        from_display: Option<String>,
        to_display: Option<String>,
        by_id: i64,
    }

    let rows = match sqlx::query_as::<_, HistRow>(
        r#"
        SELECT 'version'                        AS kind,
               v.version                        AS version,
               v.title                          AS title,
               v.edited_at                      AS at,
               u.username                       AS by_name,
               u.display_name                   AS by_display,
               NULL::uuid                       AS block_id,
               NULL::boolean                    AS checked,
               v.summary                        AS summary,
               CASE WHEN jsonb_typeof(v.doc -> 'blocks') = 'array'
                    THEN jsonb_array_length(v.doc -> 'blocks')::int ELSE 0 END AS block_count,
               NULL::text                       AS prop,
               NULL::text                       AS from_value,
               NULL::text                       AS to_value,
               NULL::text                       AS from_display,
               NULL::text                       AS to_display,
               v.edited_by                      AS by_id
          FROM community.page_versions v
          JOIN public.users u ON u.id = v.edited_by
         WHERE v.page_id = $1
           AND v.edited_at >= COALESCE($2, '-infinity'::timestamptz)
        UNION ALL
        SELECT 'check', NULL::int, NULL::text, e.at, cu.username, cu.display_name,
               e.block_id, e.checked, NULL::text, NULL::int,
               NULL::text, NULL::text, NULL::text, NULL::text, NULL::text, e.by_user_id
          FROM community.checklist_events e
          JOIN public.users cu ON cu.id = e.by_user_id
         WHERE e.page_id = $1
           AND e.at >= COALESCE($2, '-infinity'::timestamptz)
        UNION ALL
        SELECT 'property', NULL::int, NULL::text, pe.at, pu.username, pu.display_name,
               NULL::uuid, NULL::boolean, NULL::text, NULL::int,
               pe.prop, pe.from_value, pe.to_value, NULL::text, NULL::text, pe.by_user_id
          FROM community.page_property_events pe
          JOIN public.users pu ON pu.id = pe.by_user_id
         WHERE pe.page_id = $1
           AND pe.at >= COALESCE($2, '-infinity'::timestamptz)
        UNION ALL
        SELECT 'handover', NULL::int, NULL::text, h.at, hb.username, hb.display_name,
               NULL::uuid, NULL::boolean, h.kept_level, h.page_count,
               NULL::text, hf.username, ht.username, hf.display_name, ht.display_name, h.by_user_id
          FROM community.handovers h
          JOIN public.users hb ON hb.id = h.by_user_id
          JOIN public.users hf ON hf.id = h.from_user_id
          JOIN public.users ht ON ht.id = h.to_user_id
         WHERE h.root_page_id = $1
           AND h.at >= COALESCE($2, '-infinity'::timestamptz)
         ORDER BY at DESC
         LIMIT $3
        "#,
    )
    .bind(row.id)
    .bind(gate.since)
    .bind(HISTORY_LIMIT)
    .fetch_all(pool)
    .await
    {
        Ok(r) => r,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let mut restored_into: HashMap<i32, i32> = HashMap::new();
    for r in &rows {
        if r.kind == "version" {
            if let Some(ver) = r.version {
                if let Some(from) = parse_restore_source(r.summary.as_deref()) {
                    restored_into.insert(ver + 1, from);
                }
            }
        }
    }

    struct EvEntry {
        at: DateTime<Utc>,
        by_id: i64,
        kind: String,
        prop: Option<String>,
        val: Value,
    }

    let mut events = Vec::with_capacity(rows.len() + 1);
    events.push(EvEntry {
        at: row.updated_at,
        by_id: row.last_edited_by.unwrap_or(0),
        kind: "version".to_string(),
        prop: None,
        val: json!({
            "kind": "version",
            "version": row.doc_version,
            "is_current": true,
            "title": row.title,
            "by": row.editor_username.as_deref().unwrap_or(""),
            "by_display_name": row.editor_display_name,
            "at": row.updated_at,
            "block_count": row.block_count,
            "restored_from": restored_into.get(&row.doc_version).copied(),
        }),
    });

    for r in rows {
        let val = match r.kind.as_str() {
            "version" => {
                let ver = r.version.unwrap_or(0);
                json!({
                    "kind": "version",
                    "version": ver,
                    "is_current": false,
                    "title": r.title.unwrap_or_default(),
                    "by": r.by_name,
                    "by_display_name": r.by_display,
                    "at": r.at,
                    "block_count": r.block_count.unwrap_or(0),
                    "restored_from": restored_into.get(&ver).copied(),
                })
            }
            "property" => json!({
                "kind": "property",
                "prop": r.prop.as_deref().unwrap_or(""),
                "from": r.from_value,
                "to": r.to_value,
                "by": r.by_name,
                "by_display_name": r.by_display,
                "at": r.at,
            }),
            "handover" => json!({
                "kind": "handover",
                "from": r.from_value.unwrap_or_default(),
                "to": r.to_value.unwrap_or_default(),
                "from_display_name": r.from_display,
                "to_display_name": r.to_display,
                "kept": r.summary,
                "page_count": r.block_count.unwrap_or(0),
                "by": r.by_name,
                "by_display_name": r.by_display,
                "at": r.at,
            }),
            _ => json!({
                "kind": "check",
                "block_id": r.block_id.map(|u| u.to_string()).unwrap_or_default(),
                "checked": r.checked.unwrap_or(false),
                "by": r.by_name,
                "by_display_name": r.by_display,
                "at": r.at,
            }),
        };
        events.push(EvEntry {
            at: r.at,
            by_id: r.by_id,
            kind: r.kind,
            prop: r.prop,
            val,
        });
    }

    events.sort_by(|a, b| b.at.cmp(&a.at));
    if events.len() > HISTORY_LIMIT as usize {
        events.truncate(HISTORY_LIMIT as usize);
    }

    let sug_versions = match load_suggestion_versions(pool, row.id, gate.since).await {
        Ok(m) => m,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };
    let suggestions_list: Vec<Value> = sug_versions.into_values().collect();

    let auth_row = to_authz_page(&row);
    let is_anon = community_page_is_anon(&auth_row);
    let mut final_events: Vec<Value> = if is_anon {
        let author_id = row.author_id.unwrap_or(0);
        let by_ids: Vec<i64> = events.iter().map(|e| e.by_id).collect();
        let labels = match community_anon_label_map(pool, row.id, author_id, &by_ids).await {
            Ok(l) => l,
            Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
        };
        events
            .into_iter()
            .map(|mut e| {
                let is_hide = e.kind == "property" && e.prop.as_deref() == Some("hide");
                let label = if is_hide {
                    "관리자".to_string()
                } else {
                    labels
                        .get(&e.by_id)
                        .cloned()
                        .unwrap_or_else(|| community_anon_label(e.by_id == author_id, None))
                };
                if let Some(obj) = e.val.as_object_mut() {
                    obj.insert("by".to_string(), Value::String(label.clone()));
                    obj.insert("by_display_name".to_string(), Value::String(label));
                    obj.insert(
                        "by_is_me".to_string(),
                        Value::Bool(!is_hide && e.by_id == session.user.id),
                    );
                    if e.kind == "property" && e.prop.as_deref() == Some("assignee") {
                        obj.insert("from".to_string(), Value::Null);
                        obj.insert("to".to_string(), Value::Null);
                    }
                    if e.kind == "handover" {
                        obj.insert("from".to_string(), Value::Null);
                        obj.insert("to".to_string(), Value::Null);
                        obj.insert("from_display_name".to_string(), Value::Null);
                        obj.insert("to_display_name".to_string(), Value::Null);
                    }
                }
                e.val
            })
            .collect()
    } else {
        events.into_iter().map(|e| e.val).collect()
    };

    let total = final_events.len();
    let mut payload = json!({
        "suggestions": if is_anon { Vec::new() } else { suggestions_list },
        "page": {
            "id": row.public_id.to_string(),
            "title": row.title,
            "doc_version": row.doc_version,
        },
        "events": std::mem::take(&mut final_events),
        "total": total,
        "limit": HISTORY_LIMIT,
    });

    if is_anon {
        payload = community_anon_scrub(payload);
    }
    if form_identity_hidden(pool, &session.user, &row).await {
        payload = form_redact_metadata(payload);
    }

    (StatusCode::OK, Json(payload)).into_response()
}

// ─────────────────────────────────────────────────────────────────────────────
// 5. trash_list (GET /api/me/trash)
// ─────────────────────────────────────────────────────────────────────────────

/// Lists pages deleted by the current user within the last 30 days (`GET /api/me/trash`).
pub async fn trash_list(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.read",
        "GET /api/me/trash",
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
    struct TrashRow {
        public_id: Uuid,
        title: String,
        icon: Option<String>,
        visibility: String,
        deleted_at: DateTime<Utc>,
        purge_after: Option<DateTime<Utc>>,
        space_kind: String,
        space_name: String,
        had_parent: bool,
        descendants: i64,
    }

    let mut qb: QueryBuilder<'_, Postgres> = QueryBuilder::new(
        "WITH RECURSIVE roots AS ( \
            SELECT p.id, p.public_id, p.title, p.icon, p.visibility, p.deleted_at, p.purge_after, \
                   s.kind AS space_kind, s.name AS space_name, \
                   (p.parent_page_id IS NOT NULL) AS had_parent \
              FROM community.pages p \
              JOIN community.spaces s ON s.id = p.space_id \
              LEFT JOIN public.users owner ON owner.id = s.owner_user_id \
              LEFT JOIN community.spaces pb ON pb.id = p.published_board_id \
              LEFT JOIN community.pages par ON par.id = p.parent_page_id ",
    );
    push_share_rank_join(&mut qb, effective_share_viewer_id(&session.user));
    qb.push(
        " WHERE p.deleted_at IS NOT NULL \
            AND p.purged_at IS NULL \
            AND p.deleted_by = ",
    );
    qb.push_bind(session.user.id);
    qb.push(
        " AND p.deleted_at > now() - interval '30 days' \
          AND (p.parent_page_id IS NULL OR par.deleted_at IS NULL) \
          AND ",
    );
    community_visible_pages_where(&mut qb, &session.user, &perms);
    qb.push(
        "), down AS ( \
            SELECT r.id AS root_id, r.id, r.deleted_at FROM roots r \
            UNION ALL \
            SELECT d.root_id, c.id, d.deleted_at \
              FROM community.pages c \
              JOIN down d ON c.parent_page_id = d.id \
             WHERE c.deleted_at = d.deleted_at \
        ) \
        SELECT r.public_id, r.title, r.icon, r.visibility, r.deleted_at, r.purge_after, \
               r.space_kind, r.space_name, r.had_parent, \
               (SELECT count(*) - 1 FROM down d WHERE d.root_id = r.id)::bigint AS descendants \
          FROM roots r \
         ORDER BY r.deleted_at DESC, r.id DESC \
         LIMIT ",
    );
    qb.push_bind(TRASH_LIMIT);

    let rows = match qb.build_query_as::<TrashRow>().fetch_all(pool).await {
        Ok(r) => r,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let pages: Vec<Value> = rows
        .into_iter()
        .map(|r| {
            json!({
                "id": r.public_id.to_string(),
                "title": r.title,
                "icon": r.icon,
                "visibility": r.visibility,
                "deleted_at": r.deleted_at,
                "purge_after": r.purge_after,
                "space": { "kind": r.space_kind, "name": r.space_name },
                "descendants": r.descendants,
                "had_parent": r.had_parent,
            })
        })
        .collect();

    let total = pages.len();
    (
        StatusCode::OK,
        Json(json!({
            "pages": pages,
            "total": total,
            "keep_days": 30,
        })),
    )
        .into_response()
}

// ─────────────────────────────────────────────────────────────────────────────
// 6. page_restore (POST /api/pages/{id}/restore)
// ─────────────────────────────────────────────────────────────────────────────

async fn db_sync_row_in_tx(
    tx: &mut sqlx::Transaction<'_, Postgres>,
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

/// Restores a soft-deleted page branch from trash (`POST /api/pages/{id}/restore`),
/// lifting it to root if its original parent is still deleted or narrower.
pub async fn page_restore(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(id_str): AxumPath<String>,
    body: Option<Json<Value>>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.write",
        "POST /api/pages/{id}/restore",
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

    let Some(public_id) = parse_uuid_str(&id_str) else {
        return json_err(StatusCode::NOT_FOUND, authz::MSG_NOT_FOUND);
    };

    let pool = state.db.pool();
    let sql_incl_deleted = format!("{} WHERE p.public_id = $2", community_page_row_sql(false));
    let row = match sqlx::query_as::<_, PageRow>(&sql_incl_deleted)
        .bind(effective_share_viewer_id(&session.user))
        .bind(public_id)
        .fetch_optional(pool)
        .await
    {
        Ok(Some(r)) => r,
        Ok(None) => return json_err(StatusCode::NOT_FOUND, authz::MSG_NOT_FOUND),
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    if row.deleted_at.is_none() || row.purged_at.is_some() {
        return json_err(StatusCode::NOT_FOUND, authz::MSG_NOT_FOUND);
    }

    let due: bool = sqlx::query_scalar(
        "SELECT COALESCE(purge_after IS NOT NULL AND purge_after <= now(), false) \
           FROM community.pages WHERE id = $1",
    )
    .bind(row.id)
    .fetch_one(pool)
    .await
    .unwrap_or(false);
    if due {
        return json_err(StatusCode::NOT_FOUND, authz::MSG_NOT_FOUND);
    }

    let page_id = row.id;
    let page_title = target_title(&row.title);
    let auth_u = AuthUser::from(&session.user);
    let auth_row = to_authz_page(&row);
    let (may_restore, restore_code) = authz::decide_page_restore(&auth_u, &auth_row);
    if !may_restore {
        if restore_code == authz::CODE_NOT_OWNER {
            let det = json!({ "page_title": page_title });
            audit_community(
                &state,
                &ctx,
                Some(&session.user),
                "page.restore",
                Some("page"),
                Some(page_id),
                Some(&page_title),
                "deny",
                Some(authz::CODE_NOT_OWNER),
                Some(&det),
                "페이지 복원 거부",
            )
            .await;
        } else {
            tracing::warn!(request_id = %ctx.request_id, code = restore_code, page_id, "community page.restore deny");
        }
        return json_err(StatusCode::FORBIDDEN, authz::MSG_FORBIDDEN);
    }

    if row.deleted_by != Some(session.user.id) {
        let det = json!({ "page_title": page_title });
        audit_community(
            &state,
            &ctx,
            Some(&session.user),
            "page.restore",
            Some("page"),
            Some(page_id),
            Some(&page_title),
            "deny",
            Some(authz::CODE_NOT_OWNER),
            Some(&det),
            "타인이 삭제한 페이지 복원 거부",
        )
        .await;
        return json_err(StatusCode::FORBIDDEN, authz::MSG_FORBIDDEN);
    }

    let mut moved_to_root = false;
    let mut moved_reason: Option<&'static str> = None;

    if let Some(par_id) = row.parent_page_id {
        #[derive(sqlx::FromRow)]
        struct ParentVisRow {
            visibility: String,
            published_from: Option<String>,
        }
        let parent = match sqlx::query_as::<_, ParentVisRow>(
            "SELECT visibility, published_from \
               FROM community.pages \
              WHERE id = $1 AND space_id = $2 AND deleted_at IS NULL",
        )
        .bind(par_id)
        .bind(row.space_id)
        .fetch_optional(pool)
        .await
        {
            Ok(p) => p,
            Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
        };

        if let Some(par) = parent {
            if row.space_kind == "personal" {
                let widest_rank: Option<i32> = sqlx::query_scalar(
                    r#"
                    WITH RECURSIVE down AS (
                        SELECT p.id,
                               (CASE WHEN p.visibility = 'published' THEN p.published_from ELSE p.visibility END) AS visibility,
                               p.deleted_at
                          FROM community.pages p
                         WHERE p.id = $1 AND p.deleted_at IS NOT NULL
                        UNION ALL
                        SELECT c.id,
                               (CASE WHEN c.visibility = 'published' THEN c.published_from ELSE c.visibility END),
                               c.deleted_at
                          FROM community.pages c
                          JOIN down d ON c.parent_page_id = d.id
                         WHERE c.deleted_at = d.deleted_at
                    )
                    SELECT max(CASE visibility
                                WHEN 'private' THEN 0
                                WHEN 'team' THEN 1
                                WHEN 'internal' THEN 2
                                WHEN 'published' THEN 3
                                END)::int AS widest_rank
                      FROM down
                    "#,
                )
                .bind(page_id)
                .fetch_one(pool)
                .await
                .unwrap_or(None);

                let rank = widest_rank.unwrap_or(0);
                let widest = match rank {
                    0 => "private",
                    1 => "team",
                    2 => "internal",
                    _ => "published",
                };
                let par_base = if par.visibility == "published" {
                    par.published_from.as_deref().unwrap_or("")
                } else {
                    par.visibility.as_str()
                };
                if !authz::fits_under_parent(widest, Some(par_base)) {
                    moved_to_root = true;
                    moved_reason = Some("parent_narrower");
                }
            }
        } else {
            moved_to_root = true;
            moved_reason = Some("parent_deleted");
        }
    }

    let mut tx = match pool.begin().await {
        Ok(t) => t,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let restored_res = match sqlx::query(
        r#"
        WITH RECURSIVE down AS (
            SELECT p.id, p.deleted_at
              FROM community.pages p
             WHERE p.id = $1 AND p.deleted_at IS NOT NULL AND p.purged_at IS NULL
            UNION ALL
            SELECT c.id, d.deleted_at
              FROM community.pages c
              JOIN down d ON c.parent_page_id = d.id
             WHERE c.deleted_at = d.deleted_at
               AND c.purged_at IS NULL
        )
        UPDATE community.pages
           SET deleted_at = NULL,
               deleted_by = NULL,
               purge_after = NULL,
               updated_at = now()
         WHERE id IN (SELECT id FROM down)
           AND purged_at IS NULL
        "#,
    )
    .bind(page_id)
    .execute(&mut *tx)
    .await
    {
        Ok(r) => r,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let restored = restored_res.rows_affected() as i64;
    if restored < 1 {
        let _ = tx.rollback().await;
        return json_err(StatusCode::NOT_FOUND, authz::MSG_NOT_FOUND);
    }

    if moved_to_root {
        let pos = match community_next_position(&mut *tx, row.space_id, None).await {
            Ok(p) => p,
            Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
        };
        if sqlx::query(
            "UPDATE community.pages \
                SET parent_page_id = NULL, position = $1, updated_at = now() \
              WHERE id = $2 AND deleted_at IS NULL",
        )
        .bind(pos)
        .bind(page_id)
        .execute(&mut *tx)
        .await
        .is_err()
        {
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
        }
        if db_sync_row_in_tx(&mut tx, page_id, session.user.id)
            .await
            .is_err()
        {
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
        }
    }

    if tx.commit().await.is_err() {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    let mut det = Map::new();
    det.insert("granted_by".to_string(), json!(restore_code));
    det.insert("page_title".to_string(), json!(page_title));
    det.insert("cascaded".to_string(), json!(restored - 1));
    det.insert("moved_to_root".to_string(), json!(moved_to_root));
    let det_val = Value::Object(community_anon_audit_detail(&auth_row, det));

    audit_community(
        &state,
        &ctx,
        Some(&session.user),
        "page.restore",
        Some("page"),
        Some(page_id),
        Some(&page_title),
        "allow",
        Some(restore_code),
        Some(&det_val),
        "휴지통 페이지 복원",
    )
    .await;

    (
        StatusCode::OK,
        Json(json!({
            "page": {
                "id": public_id.to_string(),
                "title": row.title,
            },
            "restored": restored,
            "moved_to_root": moved_to_root,
            "moved_reason": moved_reason,
        })),
    )
        .into_response()
}

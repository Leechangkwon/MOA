use std::collections::{HashMap, HashSet};

use axum::body::Bytes;
use axum::extract::{Extension, Path as AxumPath, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use chrono::{DateTime, NaiveDate, Utc};
use serde_json::{json, Map, Value};
use sqlx::{FromRow, Postgres, QueryBuilder, Row as _};
use uuid::Uuid;

use moa_core::authz::{can_community_write, PermissionSpec};
use moa_core::RequestContext;
use moa_db::models::UserRow;

use crate::authz::{
    decide_page_change, decide_page_manage, decide_page_read, CODE_ADMIN_ALL,
    CODE_BOARD_MODERATOR, CODE_NOT_FOUND, CODE_NOT_OWNER, CODE_SAME_TEAM, MSG_FORBIDDEN,
    MSG_NOT_FOUND,
};
use crate::context::{
    audit_community, bad_req, json_err, parse_uuid_str, require_community, CommunityState,
};
use crate::db_props::{
    canon_json, clean_day, clean_name, clean_options, clean_value, clean_view, compile_filter_parts,
    compile_sort_parts, compile_summary, community_chart_data, community_db_effective,
    community_db_person_ok, community_db_ref_titles, community_db_refs_ok, community_db_row,
    community_db_schema_of, community_db_values_out, community_db_values_visible,
    community_db_views_of, community_dependency_ok, community_form_public_allowed,
    community_project_color_for_space, community_task_dates, date_range, display_value, find_prop,
    format_db_version, new_key, new_view_id, project_preset, prop_shape_ok, push_date_range_sql,
    push_filter_sql, push_sort_sql, push_summary_select, seoul_today_str, to_auth_page_row,
    to_auth_user_from_row, version_matches, view_fields, ChartDataError, PropDef, MAX_OPTIONS,
    MAX_PROPS, MAX_VIEWS, NAME_MAX, PUBLIC_FORM_TYPES, SECTION_KEY, TYPES,
};
use crate::shared_sql::{
    community_insert_property_event, community_page_row_nodoc, community_visible_pages_where,
    effective_share_viewer_id, load_user_permissions, push_share_rank_join, PageRow,
};

const MSG_BAD_REQUEST: &str = "입력한 내용을 다시 확인해 주세요";

// ─── Shared Helpers ──────────────────────────────────────────────────────────

pub fn community_target_title(title: &str) -> String {
    if title.chars().count() > 30 {
        title.chars().take(30).collect()
    } else {
        title.to_string()
    }
}

fn json_reason(status: StatusCode, msg: &str, reason: &str) -> Response {
    (status, Json(json!({ "error": msg, "reason": reason }))).into_response()
}

fn db_err_response(err: sqlx::Error) -> Response {
    tracing::error!(error = %err, "database handler query failed");
    json_err(
        StatusCode::INTERNAL_SERVER_ERROR,
        "요청을 처리하지 못했습니다",
    )
}

fn parse_json_object(body: &Bytes) -> Result<Map<String, Value>, Response> {
    let val: Value = serde_json::from_slice(body).map_err(|_| bad_req(MSG_BAD_REQUEST))?;
    match val {
        Value::Object(m) => Ok(m),
        _ => Err(bad_req(MSG_BAD_REQUEST)),
    }
}

fn parse_query_int(raw: Option<&str>, default: i64, min: i64, max: i64) -> i64 {
    let Some(s) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return default;
    };
    let Ok(n) = s.parse::<i64>() else {
        return default;
    };
    n.clamp(min, max)
}

fn query_text(q: &HashMap<String, String>, key: &str, max_chars: usize) -> String {
    let Some(raw) = q.get(key) else {
        return String::new();
    };
    let trimmed = raw.trim();
    if trimmed.chars().count() <= max_chars {
        trimmed.to_string()
    } else {
        trimmed.chars().take(max_chars).collect()
    }
}

fn decode_filter_or_sort_param(
    q: &HashMap<String, String>,
    key: &str,
) -> Result<Option<Value>, Response> {
    let raw = query_text(q, key, 4000);
    if raw.is_empty() {
        return Ok(None);
    }
    let val: Value = serde_json::from_str(&raw)
        .map_err(|_| json_reason(StatusCode::BAD_REQUEST, "거르기·정렬 모양이 맞지 않습니다", "bad_filter"))?;
    if !val.is_object() && !val.is_array() {
        return Err(json_reason(
            StatusCode::BAD_REQUEST,
            "거르기·정렬 모양이 맞지 않습니다",
            "bad_filter",
        ));
    }
    Ok(Some(val))
}

fn find_view_by_id<'a>(views: &'a [Value], view_id: &str) -> Option<&'a Value> {
    views
        .iter()
        .find(|v| v.get("id").and_then(Value::as_str) == Some(view_id))
}

/// Mirrors PHP `community_history_gate`: resolves page row, verifies `decide_page_read`,
/// emits `page.read deny` on `not_owner`, and emits `page.read allow` for cross-boundary grants.
pub(crate) async fn db_history_gate(
    state: &CommunityState,
    ctx: &RequestContext,
    user: &UserRow,
    perms: &[PermissionSpec],
    public_id: Uuid,
) -> Result<(PageRow, &'static str), Response> {
    let pool = state.db.pool();
    let row = community_page_row_nodoc(pool, public_id, user)
        .await
        .map_err(db_err_response)?
        .ok_or_else(|| json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND))?;

    let page_title = community_target_title(&row.title);
    let auth_u = to_auth_user_from_row(user);
    let auth_r = to_auth_page_row(&row);
    let (may_read, read_code) = decide_page_read(&auth_u, &auth_r, perms);
    if !may_read {
        if read_code == CODE_NOT_FOUND {
            return Err(json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND));
        }
        if read_code == CODE_NOT_OWNER {
            let det = json!({ "page_title": page_title });
            audit_community(
                state,
                ctx,
                Some(user),
                "page.read",
                Some("page"),
                Some(row.id),
                Some(&page_title),
                "deny",
                Some(CODE_NOT_OWNER),
                Some(&det),
                "페이지 읽기 권한 거부",
            )
            .await;
            return Err(json_err(StatusCode::FORBIDDEN, MSG_FORBIDDEN));
        }
        tracing::warn!(
            request_id = %ctx.request_id,
            code = read_code,
            "community page.read deny (non-audit code)"
        );
        return Err(json_err(StatusCode::FORBIDDEN, MSG_FORBIDDEN));
    }

    if read_code == CODE_ADMIN_ALL
        || read_code == CODE_SAME_TEAM
        || (read_code == CODE_BOARD_MODERATOR && row.space_kind == "personal")
    {
        let det = json!({ "granted_by": read_code, "page_title": page_title });
        audit_community(
            state,
            ctx,
            Some(user),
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

    Ok((row, read_code))
}

fn map_has_unknown_keys(map: &Map<String, Value>, allowed: &[&str]) -> bool {
    map.keys().any(|k| !allowed.contains(&k.as_str()))
}

// ─── GET /community/api/databases ────────────────────────────────────────────

/// Lists visible databases optionally filtered by `?space=`.
/// Mirrors `src/community/handlers/databases_list.php`.
pub async fn databases_list(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let sess = match require_community(
        &state,
        &ctx,
        &headers,
        "community.read",
        "GET /api/databases",
        false,
        false,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let space = parse_query_int(q.get("space").map(String::as_str), 0, 0, 999_999_999);
    let pool = state.db.pool();
    let perms = match load_user_permissions(pool, &sess.user.role).await {
        Ok(p) => p,
        Err(e) => return db_err_response(e),
    };

    let mut qb: QueryBuilder<'_, Postgres> = QueryBuilder::new(
        "SELECT d.public_id, p.title \
           FROM community.databases d \
           JOIN community.pages p ON p.id = d.page_id \
           JOIN community.spaces s ON s.id = p.space_id \
           LEFT JOIN public.users owner ON owner.id = s.owner_user_id \
           LEFT JOIN community.spaces pb ON pb.id = p.published_board_id ",
    );
    push_share_rank_join(&mut qb, effective_share_viewer_id(&sess.user));
    qb.push(" WHERE (");
    qb.push_bind(space);
    qb.push(" = 0 OR p.space_id = ");
    qb.push_bind(space);
    qb.push(") AND p.deleted_at IS NULL AND (");
    community_visible_pages_where(&mut qb, &sess.user, &perms);
    qb.push(") ORDER BY p.title, p.id LIMIT 100");

    #[derive(FromRow)]
    struct DbListRow {
        public_id: Uuid,
        title: String,
    }

    let rows = match qb.build_query_as::<DbListRow>().fetch_all(pool).await {
        Ok(r) => r,
        Err(e) => return db_err_response(e),
    };

    let out: Vec<Value> = rows
        .into_iter()
        .map(|r| json!({ "id": r.public_id.to_string(), "title": r.title }))
        .collect();
    (StatusCode::OK, Json(json!({ "databases": out }))).into_response()
}

// ─── GET /community/api/databases/{id}/rows ──────────────────────────────────

/// Lists visible, filtered, sorted, and paginated rows for a database.
/// Mirrors `src/community/handlers/database_rows.php`.
pub async fn database_rows(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(id_str): AxumPath<String>,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let sess = match require_community(
        &state,
        &ctx,
        &headers,
        "community.read",
        "GET /api/databases/{id}/rows",
        false,
        false,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let Some(db_uuid) = parse_uuid_str(&id_str) else {
        return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND);
    };
    let pool = state.db.pool();
    let db_row = match community_db_row(pool, db_uuid).await {
        Ok(Some(r)) => r,
        Ok(None) => return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND),
        Err(e) => return db_err_response(e),
    };
    let perms = match load_user_permissions(pool, &sess.user.role).await {
        Ok(p) => p,
        Err(e) => return db_err_response(e),
    };
    let (db_page, _) = match db_history_gate(
        &state,
        &ctx,
        &sess.user,
        &perms,
        db_row.page_public_id,
    )
    .await
    {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    if db_page.deleted_at.is_some() {
        return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND);
    }

    let schema = community_db_schema_of(Some(&db_row.schema));
    let views = community_db_views_of(Some(&db_row.views), &schema);
    let view_id = query_text(&q, "view", 20);
    let view = if !view_id.is_empty() {
        match find_view_by_id(&views, &view_id) {
            Some(v) => Some(v.clone()),
            None => {
                return json_reason(StatusCode::BAD_REQUEST, "없는 뷰입니다", "bad_filter");
            }
        }
    } else {
        None
    };

    let req_filter = match decode_filter_or_sort_param(&q, "filter") {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    let req_sort = match decode_filter_or_sort_param(&q, "sort") {
        Ok(v) => v,
        Err(resp) => return resp,
    };

    let (use_filter, use_sort) =
        match community_db_effective(view.as_ref(), req_filter.as_ref(), req_sort.as_ref()) {
            Ok(v) => v,
            Err(reason) => {
                return json_reason(
                    StatusCode::BAD_REQUEST,
                    "거르기·정렬 모양이 맞지 않습니다",
                    reason,
                );
            }
        };
    let Ok(filter_parts) = compile_filter_parts(use_filter.as_ref(), &schema) else {
        return json_reason(
            StatusCode::BAD_REQUEST,
            "거르기·정렬 모양이 맞지 않습니다",
            "bad_filter",
        );
    };
    let Ok(sort_parts) = compile_sort_parts(use_sort.as_ref(), &schema) else {
        return json_reason(
            StatusCode::BAD_REQUEST,
            "거르기·정렬 모양이 맞지 않습니다",
            "bad_filter",
        );
    };

    let calendar = view.as_ref().is_some_and(|v| {
        matches!(
            v.get("type").and_then(Value::as_str),
            Some("calendar" | "timeline")
        )
    });
    let from = query_text(&q, "from", 20);
    let to = query_text(&q, "to", 20);
    let date_prop_q = query_text(&q, "date_prop", 20);

    let range_opt = if calendar || !from.is_empty() || !to.is_empty() {
        let dp_key = view
            .as_ref()
            .and_then(|v| v.get("date_prop").and_then(Value::as_str))
            .unwrap_or(if date_prop_q.is_empty() {
                "due"
            } else {
                date_prop_q.as_str()
            });
        match date_range(dp_key, &schema, &from, &to) {
            Ok(r) => Some(r),
            Err(_) => {
                return json_reason(
                    StatusCode::BAD_REQUEST,
                    "날짜 범위를 400일 안으로 지정해 주세요",
                    "bad_date_range",
                );
            }
        }
    } else {
        None
    };

    let per_page: i64 = if calendar { 500 } else { 100 };
    let page_no: i64 = if calendar {
        1
    } else {
        parse_query_int(q.get("page").map(String::as_str), 1, 1, 100_000)
    };
    let offset = (page_no - 1) * per_page;

    let mut qb_count: QueryBuilder<'_, Postgres> = QueryBuilder::new(
        "SELECT count(*) AS n \
           FROM community.pages p \
           JOIN community.spaces s ON s.id = p.space_id \
           LEFT JOIN public.users owner ON owner.id = s.owner_user_id \
           LEFT JOIN community.spaces pb ON pb.id = p.published_board_id ",
    );
    push_share_rank_join(&mut qb_count, effective_share_viewer_id(&sess.user));
    qb_count.push(" WHERE (p.database_id = ");
    qb_count.push_bind(db_row.id);
    qb_count.push(" OR EXISTS (SELECT 1 FROM community.task_project_placements tp WHERE tp.database_id = ");
    qb_count.push_bind(db_row.id);
    qb_count.push(" AND tp.page_id = p.id)) AND p.deleted_at IS NULL AND (");
    community_visible_pages_where(&mut qb_count, &sess.user, &perms);
    qb_count.push(") AND (");
    push_filter_sql(&mut qb_count, &filter_parts);
    qb_count.push(")");
    if let Some(ref range) = range_opt {
        qb_count.push(" AND (");
        push_date_range_sql(&mut qb_count, range);
        qb_count.push(")");
    }

    let total: i64 = match qb_count.build_query_scalar().fetch_one(pool).await {
        Ok(n) => n,
        Err(e) => return db_err_response(e),
    };

    let auth_u = to_auth_user_from_row(&sess.user);
    let auth_db_page = to_auth_page_row(&db_page);
    let can_see_identity = crate::authz::can_see_form_identity(&auth_u, &auth_db_page);

    #[derive(FromRow)]
    struct RowRecord {
        id: i64,
        public_id: Uuid,
        title: String,
        icon: Option<String>,
        form_view_id: Option<String>,
        form_anonymous: Option<bool>,
        public_form_response: bool,
        author_name: Option<String>,
        author_display_name: Option<String>,
        status: Option<String>,
        properties: Option<Value>,
        due_date: Option<NaiveDate>,
        start_date: Option<NaiveDate>,
        work_item_type: String,
        approval_state: Option<String>,
        completed_at: Option<DateTime<Utc>>,
        verified_at: Option<DateTime<Utc>>,
        verify_expires_at: Option<DateTime<Utc>>,
        created_at: DateTime<Utc>,
        updated_at: DateTime<Utc>,
        owner_name: Option<String>,
        owner_display_name: Option<String>,
        assignee_name: Option<String>,
        assignee_display_name: Option<String>,
        is_multihome: bool,
        multihome_section: Option<String>,
        comments_n: i64,
    }

    let mut qb_list: QueryBuilder<'_, Postgres> = QueryBuilder::new(
        "SELECT p.id, p.public_id, p.title, p.icon, p.form_view_id, p.form_anonymous, p.public_form_response, \
                author.username AS author_name, author.display_name AS author_display_name, \
                p.status, p.properties, p.due_date, p.start_date, p.work_item_type, p.approval_state, p.completed_at, \
                p.verified_at, p.verify_expires_at, \
                p.created_at, p.updated_at, \
                owner.username AS owner_name, owner.display_name AS owner_display_name, \
                who.username AS assignee_name, who.display_name AS assignee_display_name, \
                (p.database_id IS DISTINCT FROM ",
    );
    qb_list.push_bind(db_row.id);
    qb_list.push(
        ") AS is_multihome, \
                tp_ctx.section_value AS multihome_section, \
                (SELECT count(*) FROM community.comments c WHERE c.page_id = p.id AND c.deleted_at IS NULL AND c.hidden_at IS NULL) AS comments_n \
           FROM community.pages p \
           JOIN community.spaces s ON s.id = p.space_id \
           LEFT JOIN public.users owner ON owner.id = s.owner_user_id \
           LEFT JOIN public.users author ON author.id = p.author_id \
           LEFT JOIN public.users who ON who.id = p.assignee_id \
           LEFT JOIN community.spaces pb ON pb.id = p.published_board_id \
           LEFT JOIN community.task_project_placements tp_ctx ON tp_ctx.page_id = p.id AND tp_ctx.database_id = ",
    );
    qb_list.push_bind(db_row.id);
    qb_list.push(" ");
    push_share_rank_join(&mut qb_list, effective_share_viewer_id(&sess.user));
    qb_list.push(" WHERE (p.database_id = ");
    qb_list.push_bind(db_row.id);
    qb_list.push(" OR tp_ctx.database_id IS NOT NULL) AND p.deleted_at IS NULL AND (");
    community_visible_pages_where(&mut qb_list, &sess.user, &perms);
    qb_list.push(") AND (");
    push_filter_sql(&mut qb_list, &filter_parts);
    qb_list.push(")");
    if let Some(ref range) = range_opt {
        qb_list.push(" AND (");
        push_date_range_sql(&mut qb_list, range);
        qb_list.push(")");
    }
    push_sort_sql(&mut qb_list, &sort_parts);
    qb_list.push(" LIMIT ");
    qb_list.push_bind(per_page);
    qb_list.push(" OFFSET ");
    qb_list.push_bind(offset);

    let list_rows = match qb_list.build_query_as::<RowRecord>().fetch_all(pool).await {
        Ok(r) => r,
        Err(e) => return db_err_response(e),
    };

    let now = Utc::now();
    let row_db_ids: Vec<i64> = list_rows.iter().map(|r| r.id).collect();
    let row_uuids: Vec<Uuid> = list_rows.iter().map(|r| r.public_id).collect();
    let task_dates = match community_task_dates(pool, &row_uuids).await {
        Ok(td) => td,
        Err(e) => return db_err_response(e),
    };

    #[derive(FromRow)]
    struct RowDep {
        task_id: i64,
        pred_public_id: Uuid,
        pred_title: String,
        dep_type: String,
        lag_days: i32,
    }
    let deps_rows = if row_db_ids.is_empty() {
        Vec::new()
    } else {
        sqlx::query_as::<_, RowDep>(
            "SELECT td.task_id, o.public_id AS pred_public_id, o.title AS pred_title, td.dep_type, td.lag_days \
               FROM community.task_dependencies td \
               JOIN community.pages o ON o.id = td.predecessor_id \
              WHERE td.task_id = ANY($1) AND o.deleted_at IS NULL",
        )
        .bind(&row_db_ids)
        .fetch_all(pool)
        .await
        .unwrap_or_default()
    };
    let mut deps_by_task: HashMap<i64, Vec<Value>> = HashMap::new();
    for d in deps_rows {
        deps_by_task.entry(d.task_id).or_default().push(json!({
            "id": d.pred_public_id,
            "title": d.pred_title,
            "dep_type": d.dep_type,
            "lag_days": d.lag_days,
        }));
    }

    let raw_value_maps: Vec<Map<String, Value>> = list_rows
        .iter()
        .map(|r| {
            let mut m = community_db_values_out(&schema, r.properties.as_ref());
            if r.is_multihome {
                if let Some(ref sv) = r.multihome_section {
                    m.insert("section".to_string(), Value::String(sv.clone()));
                } else {
                    m.remove("section");
                }
            }
            m
        })
        .collect();
    let raw_value_refs: Vec<&Map<String, Value>> = raw_value_maps.iter().collect();
    let (rel_titles, file_titles) =
        match community_db_ref_titles(pool, &schema, &raw_value_refs, &sess.user, &perms).await {
            Ok(v) => v,
            Err(e) => return db_err_response(e),
        };

    let mut rows_out = Vec::with_capacity(list_rows.len());
    for (r, raw_map) in list_rows.into_iter().zip(raw_value_maps.into_iter()) {
        let verified = match r.verified_at {
            None => "none",
            Some(_) if r.verify_expires_at.is_some_and(|exp| exp < now) => "expired",
            Some(_) => "verified",
        };
        let owner_val = r.owner_name.map(|uname| {
            json!({
                "username": uname,
                "display_name": r.owner_display_name,
            })
        });
        let assignee_val = r.assignee_name.map(|uname| {
            json!({
                "username": uname,
                "display_name": r.assignee_display_name,
            })
        });
        let form_response_val = if r.form_view_id.is_some() {
            if r.public_form_response {
                Some(json!({
                    "anonymous": true,
                    "hidden": true,
                    "username": Value::Null,
                    "display_name": "공개 응답",
                }))
            } else {
                let anon = r.form_anonymous == Some(true);
                let hidden = anon && !can_see_identity;
                Some(json!({
                    "anonymous": anon,
                    "hidden": hidden,
                    "username": if hidden { Value::Null } else { json!(r.author_name) },
                    "display_name": if hidden { json!("익명 응답") } else { json!(r.author_display_name) },
                }))
            }
        } else {
            None
        };

        let visible_vals = match community_db_values_visible(
            pool,
            &schema,
            Some(&Value::Object(raw_map)),
            &sess.user,
            &perms,
            Some(&rel_titles),
        )
        .await
        {
            Ok(v) => v,
            Err(e) => return db_err_response(e),
        };

        let td = task_dates.get(&r.public_id);
        let row_deps = deps_by_task.remove(&r.id).unwrap_or_default();
        rows_out.push(json!({
            "id": r.public_id.to_string(),
            "title": r.title,
            "icon": r.icon,
            "due": r.due_date.map(|d| d.format("%Y-%m-%d").to_string()),
            "verified": verified,
            "status": r.status,
            "work_item_type": r.work_item_type,
            "approval_state": r.approval_state,
            "completed_at": r.completed_at.map(|t| t.to_rfc3339()),
            "is_multihome": r.is_multihome,
            "comments_n": r.comments_n,
            "dependencies": row_deps,
            "owner": owner_val,
            "assignee": assignee_val,
            "form_response": form_response_val,
            "values": visible_vals,
            "created_at": r.created_at.to_rfc3339(),
            "updated_at": r.updated_at.to_rfc3339(),
            "start": td.and_then(|d| d.start.clone()).or_else(|| r.start_date.map(|d| d.format("%Y-%m-%d").to_string())),
            "started": td.and_then(|d| d.started.clone()),
            "finished": td.and_then(|d| d.finished.clone()),
        }));
    }

    let can_write = can_community_write(&sess.user.role);
    let can_change = decide_page_change(&auth_u, &auth_db_page, &perms).0;
    let can_manage = decide_page_manage(&auth_u, &auth_db_page).0;

    (
        StatusCode::OK,
        Json(json!({
            "views": views,
            "view": view.as_ref().and_then(|v| v.get("id").cloned()),
            "relation_titles": rel_titles,
            "file_titles": file_titles,
            "database": {
                "id": db_row.public_id.to_string(),
                "page_id": db_row.page_public_id.to_string(),
                "schema": schema,
                "version": format_db_version(db_row.updated_at),
                "purpose": db_row.purpose,
                "color": db_row.color,
            },
            "rows": rows_out,
            "total": total,
            "truncated": calendar && total > 500,
            "page": page_no,
            "per_page": per_page,
            "can_add_rows": can_write && can_change,
            "can_edit_values": can_write && can_change,
            "can_manage_schema": can_write && can_manage,
        })),
    )
        .into_response()
}

// ─── PATCH /community/api/databases/{id}/schema ──────────────────────────────

/// Updates a database's schema (`add`, `rename`, `options`, `remove`, `depends`, `use_as`, `section`).
/// Mirrors `src/community/handlers/database_schema.php`.
pub async fn database_schema(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(id_str): AxumPath<String>,
    body_bytes: Bytes,
) -> Response {
    let sess = match require_community(
        &state,
        &ctx,
        &headers,
        "community.write",
        "PATCH /api/databases/{id}/schema",
        false,
        true,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let Some(db_uuid) = parse_uuid_str(&id_str) else {
        return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND);
    };
    let pool = state.db.pool();
    let db_row = match community_db_row(pool, db_uuid).await {
        Ok(Some(r)) => r,
        Ok(None) => return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND),
        Err(e) => return db_err_response(e),
    };

    let body = match parse_json_object(&body_bytes) {
        Ok(m) => m,
        Err(resp) => return resp,
    };
    const ALL_KEYS: &[&str] = &[
        "add", "rename", "options", "remove", "depends", "use_as", "section", "version",
    ];
    const OP_KEYS: &[&str] = &[
        "add", "rename", "options", "remove", "depends", "use_as", "section",
    ];
    if map_has_unknown_keys(&body, ALL_KEYS) {
        return bad_req(MSG_BAD_REQUEST);
    }
    let ops: Vec<&str> = OP_KEYS
        .iter()
        .copied()
        .filter(|k| body.contains_key(*k))
        .collect();
    if ops.len() != 1 {
        return bad_req(MSG_BAD_REQUEST);
    }
    let op = ops[0];
    let arg_val = &body[op];
    if op == "use_as" {
        if !matches!(arg_val.as_str(), Some("project" | "table")) {
            return bad_req(MSG_BAD_REQUEST);
        }
    } else if !arg_val.is_object() {
        return bad_req(MSG_BAD_REQUEST);
    }

    let perms = match load_user_permissions(pool, &sess.user.role).await {
        Ok(p) => p,
        Err(e) => return db_err_response(e),
    };
    let (db_page, _) = match db_history_gate(
        &state,
        &ctx,
        &sess.user,
        &perms,
        db_row.page_public_id,
    )
    .await
    {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    if db_page.deleted_at.is_some() {
        return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND);
    }
    let page_title = community_target_title(&db_page.title);

    let auth_u = to_auth_user_from_row(&sess.user);
    let auth_db_page = to_auth_page_row(&db_page);
    let (may_manage, manage_code) = decide_page_manage(&auth_u, &auth_db_page);
    if !may_manage {
        let det = json!({ "page_title": page_title, "op": op });
        audit_community(
            &state,
            &ctx,
            Some(&sess.user),
            "database.schema",
            Some("page"),
            Some(db_page.id),
            Some(&page_title),
            "deny",
            Some(CODE_NOT_OWNER),
            Some(&det),
            "데이터베이스 속성 변경 거부",
        )
        .await;
        return json_err(StatusCode::FORBIDDEN, MSG_FORBIDDEN);
    }

    if let Some(ver_val) = body.get("version") {
        let matches = ver_val
            .as_str()
            .is_some_and(|v| version_matches(v, db_row.updated_at));
        if !matches {
            return json_reason(
                StatusCode::CONFLICT,
                "그 사이 다른 사람이 속성을 바꿨습니다. 새로 고친 뒤 다시 하세요",
                "changed",
            );
        }
    }

    let mut schema = community_db_schema_of(Some(&db_row.schema));

    // Handle `use_as`
    if op == "use_as" {
        let to_arg = arg_val.as_str().unwrap_or("");
        #[derive(FromRow)]
        struct PurposeRow {
            purpose: Option<String>,
            color: Option<String>,
        }
        let cur = match sqlx::query_as::<_, PurposeRow>(
            "SELECT purpose, color FROM community.databases WHERE id = $1",
        )
        .bind(db_row.id)
        .fetch_optional(pool)
        .await
        {
            Ok(Some(c)) => c,
            Ok(None) => return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND),
            Err(e) => return db_err_response(e),
        };
        if cur.purpose.as_deref() == Some("my_tasks") {
            return json_reason(
                StatusCode::BAD_REQUEST,
                "「내 할 일」은 프로젝트·표로 바꾸지 않습니다",
                "my_tasks",
            );
        }
        let mut views = community_db_views_of(Some(&db_row.views), &schema);
        let to_purpose: Option<&str> = if to_arg == "project" {
            Some("project")
        } else {
            None
        };
        let mut color = cur.color.clone();
        let mut added_prop = false;
        let mut added_views: Vec<String> = Vec::new();
        if to_purpose == Some("project") {
            match project_preset(&schema, &views) {
                Ok(shape) => {
                    schema = shape.schema;
                    views = shape.views;
                    added_prop = shape.added_prop;
                    added_views = shape.added_views;
                }
                Err(code) => {
                    let msg = match code {
                        "name_taken" => {
                            "「섹션」 이름의 속성이 이미 있습니다. 그 속성 이름을 바꾼 뒤 다시 하세요"
                                .to_string()
                        }
                        "too_many_props" => format!("속성은 {MAX_PROPS}개까지 둡니다"),
                        "too_many_views" => format!("보기는 {MAX_VIEWS}개까지 둡니다"),
                        _ => MSG_BAD_REQUEST.to_string(),
                    };
                    return json_reason(StatusCode::BAD_REQUEST, &msg, code);
                }
            }
            if color.is_none() {
                match community_project_color_for_space(
                    pool,
                    &sess.user,
                    &perms,
                    db_page.space_id,
                )
                .await
                {
                    Ok(c) => color = Some(c.to_string()),
                    Err(e) => return db_err_response(e),
                }
            }
        }
        let shape_changed = added_prop || !added_views.is_empty();
        let changed =
            shape_changed || cur.purpose.as_deref() != to_purpose || color != cur.color;
        let mut version = format_db_version(db_row.updated_at);
        if changed {
            let schema_json = serde_json::to_value(&schema).unwrap_or_else(|_| json!([]));
            let views_json = serde_json::to_value(&views).unwrap_or_else(|_| json!([]));
            let mut tx = match pool.begin().await {
                Ok(t) => t,
                Err(e) => return db_err_response(e),
            };
            let done_ts: Option<DateTime<Utc>> = match sqlx::query_scalar(
                "UPDATE community.databases \
                    SET purpose = $1, color = $2, \
                        schema = CASE WHEN $3 THEN $4::jsonb ELSE schema END, \
                        views  = CASE WHEN $3 THEN $5::jsonb ELSE views END, \
                        updated_at = CASE WHEN $3 THEN now() ELSE updated_at END \
                  WHERE id = $6 AND updated_at = $7 \
                 RETURNING updated_at",
            )
            .bind(to_purpose)
            .bind(color.as_deref())
            .bind(shape_changed)
            .bind(&schema_json)
            .bind(&views_json)
            .bind(db_row.id)
            .bind(db_row.updated_at)
            .fetch_optional(&mut *tx)
            .await
            {
                Ok(v) => v,
                Err(e) => {
                    let _ = tx.rollback().await;
                    return db_err_response(e);
                }
            };
            let Some(new_ts) = done_ts else {
                let _ = tx.rollback().await;
                return json_reason(
                    StatusCode::CONFLICT,
                    "그 사이 다른 사람이 속성을 바꿨습니다. 새로 고친 뒤 다시 하세요",
                    "changed",
                );
            };
            if let Err(e) = tx.commit().await {
                return db_err_response(e);
            }
            version = format_db_version(new_ts);
            let det = json!({
                "page_title": page_title,
                "granted_by": manage_code,
                "op": "use_as",
                "to": to_arg,
                "added_prop": added_prop,
                "added_views": added_views,
            });
            audit_community(
                &state,
                &ctx,
                Some(&sess.user),
                "database.schema",
                Some("page"),
                Some(db_page.id),
                Some(&page_title),
                "allow",
                Some(manage_code),
                Some(&det),
                "데이터베이스 형태 변경",
            )
            .await;
        }
        return (
            StatusCode::OK,
            Json(json!({
                "database": {
                    "id": db_row.public_id.to_string(),
                    "purpose": to_purpose,
                    "color": color,
                    "schema": schema,
                    "views": views,
                    "version": version,
                },
                "added": { "prop": added_prop, "views": added_views },
                "changed": changed,
            })),
        )
            .into_response();
    }

    let arg = arg_val.as_object().expect("checked above");
    let find_index = |schema: &[PropDef], key: Option<&Value>| -> Option<usize> {
        let k = key?.as_str()?;
        schema.iter().position(|p| p.key == k)
    };

    let prop_name: String;
    match op {
        "section" => {
            if map_has_unknown_keys(arg, &["action", "value", "name"]) {
                return json_reason(
                    StatusCode::BAD_REQUEST,
                    "섹션 변경 내용을 확인해 주세요",
                    "bad_section",
                );
            }
            let Some(action) = arg.get("action").and_then(Value::as_str) else {
                return json_reason(
                    StatusCode::BAD_REQUEST,
                    "섹션 변경 내용을 확인해 주세요",
                    "bad_section",
                );
            };
            if !matches!(action, "rename" | "remove")
                || (action == "remove" && arg.contains_key("name"))
            {
                return json_reason(
                    StatusCode::BAD_REQUEST,
                    "섹션 변경 내용을 확인해 주세요",
                    "bad_section",
                );
            }
            let Some(val_str) = arg.get("value").and_then(Value::as_str) else {
                return json_reason(
                    StatusCode::BAD_REQUEST,
                    "섹션 변경 내용을 확인해 주세요",
                    "bad_section",
                );
            };
            let Some(idx) = schema.iter().position(|p| p.key == SECTION_KEY) else {
                return json_reason(
                    StatusCode::BAD_REQUEST,
                    "섹션을 찾지 못했습니다. 새로 고친 뒤 다시 하세요",
                    "unknown_section",
                );
            };
            let has_val = schema[idx]
                .options
                .as_ref()
                .is_some_and(|opts| opts.iter().any(|o| o == val_str));
            if !has_val {
                return json_reason(
                    StatusCode::BAD_REQUEST,
                    "섹션을 찾지 못했습니다. 새로 고친 뒤 다시 하세요",
                    "unknown_section",
                );
            }
            if action == "rename" {
                let Some(new_name) = arg.get("name").and_then(clean_name) else {
                    return json_reason(
                        StatusCode::BAD_REQUEST,
                        "섹션 이름은 1~50자입니다",
                        "bad_name",
                    );
                };
                let labels = schema[idx]
                    .option_labels
                    .get_or_insert_with(HashMap::new);
                labels.insert(val_str.to_string(), new_name);
            } else {
                if let Some(ref mut opts) = schema[idx].options {
                    opts.retain(|v| v != val_str);
                }
                if let Some(ref mut labels) = schema[idx].option_labels {
                    labels.remove(val_str);
                    if labels.is_empty() {
                        schema[idx].option_labels = None;
                    }
                }
            }
            if !prop_shape_ok(&schema[idx]) {
                return json_reason(
                    StatusCode::BAD_REQUEST,
                    "같은 이름의 섹션이 이미 있습니다",
                    "name_taken",
                );
            }
            prop_name = "섹션".to_string();
        }
        "add" => {
            if map_has_unknown_keys(arg, &["name", "type", "options", "target", "depends"]) {
                return bad_req(MSG_BAD_REQUEST);
            }
            if schema.len() >= MAX_PROPS {
                return json_reason(
                    StatusCode::BAD_REQUEST,
                    &format!("속성은 {MAX_PROPS}개까지 둡니다"),
                    "too_many_props",
                );
            }
            let Some(name) = arg.get("name").and_then(clean_name) else {
                return json_reason(
                    StatusCode::BAD_REQUEST,
                    &format!("속성 이름은 1~{NAME_MAX}자입니다"),
                    "bad_name",
                );
            };
            if !crate::db_props::name_free(&schema, &name, None) {
                return json_reason(
                    StatusCode::BAD_REQUEST,
                    "같은 이름의 속성이 이미 있습니다",
                    "name_taken",
                );
            }
            let Some(ptype) = arg.get("type").and_then(Value::as_str) else {
                return json_reason(
                    StatusCode::BAD_REQUEST,
                    "모르는 속성 종류입니다",
                    "bad_type",
                );
            };
            if !TYPES.contains(&ptype) {
                return json_reason(
                    StatusCode::BAD_REQUEST,
                    "모르는 속성 종류입니다",
                    "bad_type",
                );
            }
            let mut new_prop = PropDef {
                key: new_key(),
                name: name.clone(),
                prop_type: ptype.to_string(),
                options: None,
                option_labels: None,
                target: None,
                depends: None,
            };
            if matches!(ptype, "select" | "multi_select") {
                let Some(opts) = arg.get("options").and_then(|v| clean_options(v, false)) else {
                    return json_reason(
                        StatusCode::BAD_REQUEST,
                        &format!(
                            "선택지는 1~{MAX_OPTIONS}개, 각 1~{NAME_MAX}자이고 겹치면 안 됩니다"
                        ),
                        "bad_options",
                    );
                };
                new_prop.options = Some(opts);
            } else if arg.contains_key("options") {
                return json_reason(
                    StatusCode::BAD_REQUEST,
                    "선택지는 선택·다중 선택 속성에만 있습니다",
                    "bad_options",
                );
            }

            if ptype == "relation" {
                let target_uuid = arg.get("target").and_then(Value::as_str).and_then(parse_uuid_str);
                let t_db = match target_uuid {
                    Some(u) => match community_db_row(pool, u).await {
                        Ok(r) => r,
                        Err(e) => return db_err_response(e),
                    },
                    None => None,
                };
                let t_page = match t_db {
                    Some(ref d) => match community_page_row_nodoc(pool, d.page_public_id, &sess.user).await {
                        Ok(p) => p,
                        Err(e) => return db_err_response(e),
                    },
                    None => None,
                };
                let ok_target = match (&t_db, &t_page) {
                    (Some(_), Some(tp)) => {
                        tp.deleted_at.is_none()
                            && tp.space_id == db_page.space_id
                            && decide_page_read(&auth_u, &to_auth_page_row(tp), &perms).0
                    }
                    _ => false,
                };
                if !ok_target {
                    return json_reason(
                        StatusCode::BAD_REQUEST,
                        "관계는 같은 공간의, 내가 볼 수 있는 데이터베이스와만 맺습니다",
                        "bad_target",
                    );
                }
                new_prop.target = Some(t_db.unwrap().public_id.to_string());
            } else if arg.contains_key("target") {
                return json_reason(
                    StatusCode::BAD_REQUEST,
                    "대상은 관계 속성에만 있습니다",
                    "bad_target",
                );
            }

            if let Some(dep_val) = arg.get("depends") {
                let Some(dep_b) = dep_val.as_bool() else {
                    return json_reason(
                        StatusCode::BAD_REQUEST,
                        "선후행 관계는 같은 데이터베이스만 가리킵니다",
                        "bad_target",
                    );
                };
                if ptype != "relation"
                    || new_prop.target.as_deref() != Some(&db_row.public_id.to_string())
                {
                    return json_reason(
                        StatusCode::BAD_REQUEST,
                        "선후행 관계는 같은 데이터베이스만 가리킵니다",
                        "bad_target",
                    );
                }
                new_prop.depends = Some(dep_b);
            }
            schema.push(new_prop);
            prop_name = name;
        }
        "depends" => {
            if map_has_unknown_keys(arg, &["key", "depends"]) {
                return json_reason(
                    StatusCode::BAD_REQUEST,
                    "선후행 관계 설정이 맞지 않습니다",
                    "bad_value",
                );
            }
            let Some(dep_b) = arg.get("depends").and_then(Value::as_bool) else {
                return json_reason(
                    StatusCode::BAD_REQUEST,
                    "선후행 관계 설정이 맞지 않습니다",
                    "bad_value",
                );
            };
            let Some(idx) = find_index(&schema, arg.get("key")) else {
                return json_reason(
                    StatusCode::BAD_REQUEST,
                    "같은 데이터베이스 관계만 가능합니다",
                    "bad_target",
                );
            };
            if schema[idx].prop_type != "relation"
                || schema[idx].target.as_deref() != Some(&db_row.public_id.to_string())
            {
                return json_reason(
                    StatusCode::BAD_REQUEST,
                    "같은 데이터베이스 관계만 가능합니다",
                    "bad_target",
                );
            }
            schema[idx].depends = Some(dep_b);
            prop_name = schema[idx].name.clone();
        }
        "rename" => {
            if map_has_unknown_keys(arg, &["key", "name"]) {
                return bad_req(MSG_BAD_REQUEST);
            }
            let Some(idx) = find_index(&schema, arg.get("key")) else {
                return json_reason(StatusCode::BAD_REQUEST, "없는 속성입니다", "unknown_prop");
            };
            let Some(name) = arg.get("name").and_then(clean_name) else {
                return json_reason(
                    StatusCode::BAD_REQUEST,
                    &format!("속성 이름은 1~{NAME_MAX}자입니다"),
                    "bad_name",
                );
            };
            if !crate::db_props::name_free(&schema, &name, Some(&schema[idx].key)) {
                return json_reason(
                    StatusCode::BAD_REQUEST,
                    "같은 이름의 속성이 이미 있습니다",
                    "name_taken",
                );
            }
            prop_name = format!("{} → {name}", schema[idx].name);
            schema[idx].name = name;
        }
        "options" => {
            if map_has_unknown_keys(arg, &["key", "options"]) {
                return bad_req(MSG_BAD_REQUEST);
            }
            let Some(idx) = find_index(&schema, arg.get("key")) else {
                return json_reason(StatusCode::BAD_REQUEST, "없는 속성입니다", "unknown_prop");
            };
            if !matches!(schema[idx].prop_type.as_str(), "select" | "multi_select") {
                return json_reason(
                    StatusCode::BAD_REQUEST,
                    "선택지는 선택·다중 선택 속성에만 있습니다",
                    "bad_options",
                );
            }
            let allow_empty = schema[idx].key == SECTION_KEY;
            let Some(opts) = arg.get("options").and_then(|v| clean_options(v, allow_empty)) else {
                return json_reason(
                    StatusCode::BAD_REQUEST,
                    &format!(
                        "선택지는 1~{MAX_OPTIONS}개, 각 1~{NAME_MAX}자이고 겹치면 안 됩니다"
                    ),
                    "bad_options",
                );
            };
            schema[idx].options = Some(opts.clone());
            if let Some(ref mut labels) = schema[idx].option_labels {
                let keep: HashSet<&str> = opts.iter().map(String::as_str).collect();
                labels.retain(|k, _| keep.contains(k.as_str()));
                if labels.is_empty() {
                    schema[idx].option_labels = None;
                }
            }
            if !prop_shape_ok(&schema[idx]) {
                return json_reason(
                    StatusCode::BAD_REQUEST,
                    "같은 이름의 섹션이 이미 있습니다",
                    "name_taken",
                );
            }
            prop_name = schema[idx].name.clone();
        }
        "remove" => {
            if map_has_unknown_keys(arg, &["key"]) {
                return bad_req(MSG_BAD_REQUEST);
            }
            let Some(idx) = find_index(&schema, arg.get("key")) else {
                return json_reason(StatusCode::BAD_REQUEST, "없는 속성입니다", "unknown_prop");
            };
            prop_name = schema[idx].name.clone();
            schema.remove(idx);
        }
        _ => return bad_req(MSG_BAD_REQUEST),
    }

    let schema_json = serde_json::to_value(&schema).unwrap_or_else(|_| json!([]));
    let mut tx = match pool.begin().await {
        Ok(t) => t,
        Err(e) => return db_err_response(e),
    };
    if let Err(e) = sqlx::query("SELECT id FROM community.databases WHERE id = $1 FOR UPDATE")
        .bind(db_row.id)
        .fetch_optional(&mut *tx)
        .await
    {
        let _ = tx.rollback().await;
        return db_err_response(e);
    }
    for prop in &schema {
        if prop.depends == Some(true) {
            match community_dependency_ok(&mut *tx, db_row.id, &prop.key, None, None).await {
                Ok(true) => {}
                Ok(false) => {
                    let _ = tx.rollback().await;
                    return json_reason(
                        StatusCode::BAD_REQUEST,
                        "기존 관계가 순환하거나 깊이 한도를 넘습니다",
                        "dependency_cycle",
                    );
                }
                Err(e) => {
                    let _ = tx.rollback().await;
                    return db_err_response(e);
                }
            }
        }
    }

    let done_ts: Option<DateTime<Utc>> = match sqlx::query_scalar(
        "UPDATE community.databases \
            SET schema = $1::jsonb, updated_at = now() \
          WHERE id = $2 AND updated_at = $3 \
         RETURNING updated_at",
    )
    .bind(&schema_json)
    .bind(db_row.id)
    .bind(db_row.updated_at)
    .fetch_optional(&mut *tx)
    .await
    {
        Ok(v) => v,
        Err(e) => {
            let _ = tx.rollback().await;
            return db_err_response(e);
        }
    };
    let Some(new_ts) = done_ts else {
        let _ = tx.rollback().await;
        return json_reason(
            StatusCode::CONFLICT,
            "그 사이 다른 사람이 속성을 바꿨습니다. 새로 고친 뒤 다시 하세요",
            "changed",
        );
    };
    if let Err(e) = tx.commit().await {
        return db_err_response(e);
    }

    let det = json!({
        "page_title": page_title,
        "granted_by": manage_code,
        "op": op,
        "prop_name": prop_name,
    });
    audit_community(
        &state,
        &ctx,
        Some(&sess.user),
        "database.schema",
        Some("page"),
        Some(db_page.id),
        Some(&page_title),
        "allow",
        Some(manage_code),
        Some(&det),
        "데이터베이스 속성 변경",
    )
    .await;

    (
        StatusCode::OK,
        Json(json!({
            "database": {
                "id": db_row.public_id.to_string(),
                "schema": schema,
                "version": format_db_version(new_ts),
            }
        })),
    )
        .into_response()
}

// ─── PATCH /community/api/databases/{id}/views ───────────────────────────────

/// Updates saved views (`add`, `update`, `remove`) on a database.
/// Mirrors `src/community/handlers/database_views.php`.
pub async fn database_views(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(id_str): AxumPath<String>,
    body_bytes: Bytes,
) -> Response {
    let sess = match require_community(
        &state,
        &ctx,
        &headers,
        "community.write",
        "PATCH /api/databases/{id}/views",
        false,
        true,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let Some(db_uuid) = parse_uuid_str(&id_str) else {
        return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND);
    };
    let pool = state.db.pool();
    let db_row = match community_db_row(pool, db_uuid).await {
        Ok(Some(r)) => r,
        Ok(None) => return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND),
        Err(e) => return db_err_response(e),
    };

    let body = match parse_json_object(&body_bytes) {
        Ok(m) => m,
        Err(resp) => return resp,
    };
    const ALL_KEYS: &[&str] = &["add", "update", "remove", "version"];
    const OP_KEYS: &[&str] = &["add", "update", "remove"];
    if map_has_unknown_keys(&body, ALL_KEYS) {
        return bad_req(MSG_BAD_REQUEST);
    }
    let ops: Vec<&str> = OP_KEYS
        .iter()
        .copied()
        .filter(|k| body.contains_key(*k))
        .collect();
    if ops.len() != 1 || !body[ops[0]].is_object() {
        return bad_req(MSG_BAD_REQUEST);
    }
    let op = ops[0];
    let arg = body[op].as_object().expect("checked above");

    let perms = match load_user_permissions(pool, &sess.user.role).await {
        Ok(p) => p,
        Err(e) => return db_err_response(e),
    };
    let (db_page, _) = match db_history_gate(
        &state,
        &ctx,
        &sess.user,
        &perms,
        db_row.page_public_id,
    )
    .await
    {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    if db_page.deleted_at.is_some() {
        return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND);
    }
    let page_title = community_target_title(&db_page.title);

    let auth_u = to_auth_user_from_row(&sess.user);
    let auth_db_page = to_auth_page_row(&db_page);
    let (may_change, change_code) = decide_page_change(&auth_u, &auth_db_page, &perms);
    if !may_change {
        let det = json!({ "page_title": page_title, "op": op });
        audit_community(
            &state,
            &ctx,
            Some(&sess.user),
            "database.views",
            Some("page"),
            Some(db_page.id),
            Some(&page_title),
            "deny",
            Some(CODE_NOT_OWNER),
            Some(&det),
            "데이터베이스 뷰 변경 거부",
        )
        .await;
        return json_err(StatusCode::FORBIDDEN, MSG_FORBIDDEN);
    }

    if let Some(ver_val) = body.get("version") {
        let matches = ver_val
            .as_str()
            .is_some_and(|v| version_matches(v, db_row.updated_at));
        if !matches {
            return json_reason(
                StatusCode::CONFLICT,
                "그 사이 다른 사람이 바꿨습니다. 새로 고친 뒤 다시 하세요",
                "changed",
            );
        }
    }

    let schema = community_db_schema_of(Some(&db_row.schema));
    let mut views = community_db_views_of(Some(&db_row.views), &schema);

    let target_idx = arg
        .get("id")
        .and_then(Value::as_str)
        .and_then(|id| views.iter().position(|v| v.get("id").and_then(Value::as_str) == Some(id)));
    let target_is_form = target_idx.is_some_and(|idx| {
        views[idx].get("type").and_then(Value::as_str) == Some("form")
    });
    if (arg.get("type").and_then(Value::as_str) == Some("form") || target_is_form)
        && !decide_page_manage(&auth_u, &auth_db_page).0
    {
        return json_err(StatusCode::FORBIDDEN, MSG_FORBIDDEN);
    }

    let bad_view = |m: &str| json_reason(StatusCode::BAD_REQUEST, m, "bad_view");

    let view_name: String;
    match op {
        "add" => {
            if views.len() >= MAX_VIEWS {
                return bad_view(&format!("뷰는 {MAX_VIEWS}개까지 둡니다"));
            }
            let Some(clean) = clean_view(&Value::Object(arg.clone()), &schema) else {
                return bad_view("뷰의 이름·종류·거르기·정렬 모양이 맞지 않습니다");
            };
            let cname = clean
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("");
            if views.iter().any(|v| {
                v.get("name")
                    .and_then(Value::as_str)
                    .is_some_and(|n| n.to_lowercase() == cname.to_lowercase())
            }) {
                return bad_view("같은 이름의 뷰가 이미 있습니다");
            }
            let mut obj = Map::new();
            obj.insert("id".to_string(), Value::String(new_view_id()));
            if let Some(cm) = clean.as_object() {
                for (k, v) in cm {
                    obj.insert(k.clone(), v.clone());
                }
            }
            view_name = cname.to_string();
            views.push(Value::Object(obj));
        }
        "update" => {
            let Some(idx) = target_idx else {
                return bad_view("없는 뷰입니다");
            };
            let existing_obj = views[idx].as_object().cloned().unwrap_or_default();
            let mut merged = Map::new();
            for (k, v) in &existing_obj {
                if k != "id" {
                    merged.insert(k.clone(), v.clone());
                }
            }
            let existing_type = merged
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let next_type = arg
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or(existing_type.as_str())
                .to_string();
            let allowed_fields = view_fields(&next_type);
            if let Some(req_t) = arg.get("type").and_then(Value::as_str) {
                if req_t != existing_type {
                    merged.retain(|k, _| allowed_fields.contains(&k.as_str()));
                }
            }
            for k in allowed_fields {
                if let Some(val) = arg.get(*k) {
                    if val.is_null() {
                        merged.remove(*k);
                    } else {
                        merged.insert((*k).to_string(), val.clone());
                    }
                }
            }
            for k in arg.keys() {
                if k != "id" && !allowed_fields.contains(&k.as_str()) {
                    return bad_req(MSG_BAD_REQUEST);
                }
            }
            let Some(clean) = clean_view(&Value::Object(merged), &schema) else {
                return bad_view("뷰의 이름·종류·거르기·정렬 모양이 맞지 않습니다");
            };
            let cname = clean
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("");
            if views.iter().enumerate().any(|(j, other)| {
                j != idx
                    && other
                        .get("name")
                        .and_then(Value::as_str)
                        .is_some_and(|n| n.to_lowercase() == cname.to_lowercase())
            }) {
                return bad_view("같은 이름의 뷰가 이미 있습니다");
            }
            let existing_id = existing_obj
                .get("id")
                .cloned()
                .unwrap_or_else(|| Value::String(new_view_id()));
            let mut obj = Map::new();
            obj.insert("id".to_string(), existing_id);
            if let Some(cm) = clean.as_object() {
                for (k, v) in cm {
                    obj.insert(k.clone(), v.clone());
                }
            }
            view_name = cname.to_string();
            views[idx] = Value::Object(obj);
        }
        "remove" => {
            let Some(idx) = target_idx else {
                return bad_view("없는 뷰입니다");
            };
            if map_has_unknown_keys(arg, &["id"]) {
                return bad_view("없는 뷰입니다");
            }
            view_name = views[idx]
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            views.remove(idx);
        }
        _ => return bad_req(MSG_BAD_REQUEST),
    }

    for candidate in &views {
        if candidate.get("type").and_then(Value::as_str) == Some("form")
            && candidate.get("public").and_then(Value::as_bool) == Some(true)
        {
            match community_form_public_allowed(pool, &db_page, &sess.user).await {
                Ok(true) => {}
                Ok(false) => return json_err(StatusCode::FORBIDDEN, MSG_FORBIDDEN),
                Err(e) => return db_err_response(e),
            }
            if let Some(qs) = candidate.get("questions").and_then(Value::as_array) {
                for q in qs {
                    let pkey = q.get("prop").and_then(Value::as_str).unwrap_or("");
                    let ptype = if pkey == "title" {
                        "text"
                    } else {
                        find_prop(&schema, pkey)
                            .map(|p| p.prop_type.as_str())
                            .unwrap_or("")
                    };
                    if !PUBLIC_FORM_TYPES.contains(&ptype) {
                        return bad_view("공개 폼에 넣을 수 없는 질문입니다");
                    }
                }
            }
        }
    }

    let views_json = serde_json::to_value(&views).unwrap_or_else(|_| json!([]));
    let mut tx = match pool.begin().await {
        Ok(t) => t,
        Err(e) => return db_err_response(e),
    };
    let done_ts: Option<DateTime<Utc>> = match sqlx::query_scalar(
        "UPDATE community.databases \
            SET views = $1::jsonb, updated_at = now() \
          WHERE id = $2 AND updated_at = $3 \
         RETURNING updated_at",
    )
    .bind(&views_json)
    .bind(db_row.id)
    .bind(db_row.updated_at)
    .fetch_optional(&mut *tx)
    .await
    {
        Ok(v) => v,
        Err(e) => {
            let _ = tx.rollback().await;
            return db_err_response(e);
        }
    };
    let Some(new_ts) = done_ts else {
        let _ = tx.rollback().await;
        return json_reason(
            StatusCode::CONFLICT,
            "그 사이 다른 사람이 바꿨습니다. 새로 고친 뒤 다시 하세요",
            "changed",
        );
    };
    if let Err(e) = tx.commit().await {
        return db_err_response(e);
    }

    let det = json!({
        "page_title": page_title,
        "granted_by": change_code,
        "op": op,
        "view_name": view_name,
    });
    audit_community(
        &state,
        &ctx,
        Some(&sess.user),
        "database.views",
        Some("page"),
        Some(db_page.id),
        Some(&page_title),
        "allow",
        Some(change_code),
        Some(&det),
        "데이터베이스 뷰 변경",
    )
    .await;

    (
        StatusCode::OK,
        Json(json!({
            "views": views,
            "version": format_db_version(new_ts),
        })),
    )
        .into_response()
}

// ─── GET /community/api/databases/{id}/summary ───────────────────────────────

/// Computes summary aggregates (`total`, `done`, per-property `filled`/`sum`/`avg`/`checked`/`next`)
/// strictly over visible, filtered rows.
/// Mirrors `src/community/handlers/database_summary.php`.
pub async fn database_summary(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(id_str): AxumPath<String>,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let sess = match require_community(
        &state,
        &ctx,
        &headers,
        "community.read",
        "GET /api/databases/{id}/summary",
        false,
        false,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let Some(db_uuid) = parse_uuid_str(&id_str) else {
        return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND);
    };
    let pool = state.db.pool();
    let db_row = match community_db_row(pool, db_uuid).await {
        Ok(Some(r)) => r,
        Ok(None) => return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND),
        Err(e) => return db_err_response(e),
    };
    let perms = match load_user_permissions(pool, &sess.user.role).await {
        Ok(p) => p,
        Err(e) => return db_err_response(e),
    };
    let (db_page, _) = match db_history_gate(
        &state,
        &ctx,
        &sess.user,
        &perms,
        db_row.page_public_id,
    )
    .await
    {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    if db_page.deleted_at.is_some() {
        return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND);
    }

    let schema = community_db_schema_of(Some(&db_row.schema));
    let views = community_db_views_of(Some(&db_row.views), &schema);
    let view_id = query_text(&q, "view", 20);
    let view = if !view_id.is_empty() {
        match find_view_by_id(&views, &view_id) {
            Some(v) => Some(v.clone()),
            None => {
                return json_reason(StatusCode::BAD_REQUEST, "없는 뷰입니다", "bad_filter");
            }
        }
    } else {
        None
    };

    let req_filter = match decode_filter_or_sort_param(&q, "filter") {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    let (use_filter, _) = match community_db_effective(view.as_ref(), req_filter.as_ref(), None) {
        Ok(v) => v,
        Err(reason) => {
            return json_reason(
                StatusCode::BAD_REQUEST,
                "거르기 모양이 맞지 않습니다",
                reason,
            );
        }
    };
    let Ok(filter_parts) = compile_filter_parts(use_filter.as_ref(), &schema) else {
        return json_reason(
            StatusCode::BAD_REQUEST,
            "거르기 모양이 맞지 않습니다",
            "bad_filter",
        );
    };

    let compiled = compile_summary(&schema);
    let today = seoul_today_str();

    let mut qb: QueryBuilder<'_, Postgres> = QueryBuilder::new(
        "SELECT count(*)::bigint AS total, \
                count(*) FILTER (WHERE p.status = 'done')::bigint AS done, \
                count(*) FILTER (WHERE COALESCE(p.status, 'todo') <> 'done')::bigint AS incomplete, \
                count(*) FILTER (WHERE p.due_date IS NOT NULL AND p.due_date < ",
    );
    qb.push_bind(today.clone());
    qb.push("::date AND COALESCE(p.status, 'todo') <> 'done')::bigint AS overdue, \
                count(*) FILTER (WHERE p.assignee_id IS NULL AND COALESCE(p.status, 'todo') <> 'done')::bigint AS unassigned");
    push_summary_select(&mut qb, &compiled, &today);
    qb.push(
        " FROM community.pages p \
          JOIN community.spaces s ON s.id = p.space_id \
          LEFT JOIN public.users owner ON owner.id = s.owner_user_id \
          LEFT JOIN community.spaces pb ON pb.id = p.published_board_id ",
    );
    push_share_rank_join(&mut qb, effective_share_viewer_id(&sess.user));
    qb.push(" WHERE (p.database_id = ");
    qb.push_bind(db_row.id);
    qb.push(" OR EXISTS (SELECT 1 FROM community.task_project_placements tp WHERE tp.database_id = ");
    qb.push_bind(db_row.id);
    qb.push(" AND tp.page_id = p.id)) AND p.deleted_at IS NULL AND (");
    community_visible_pages_where(&mut qb, &sess.user, &perms);
    qb.push(") AND (");
    push_filter_sql(&mut qb, &filter_parts);
    qb.push(")");

    let pg_row = match qb.build().fetch_one(pool).await {
        Ok(r) => r,
        Err(e) => return db_err_response(e),
    };

    let total: i64 = pg_row.try_get::<Option<i64>, _>("total").ok().flatten().unwrap_or(0);
    let done: i64 = pg_row.try_get::<Option<i64>, _>("done").ok().flatten().unwrap_or(0);
    let incomplete: i64 = pg_row.try_get::<Option<i64>, _>("incomplete").ok().flatten().unwrap_or(0);
    let overdue: i64 = pg_row.try_get::<Option<i64>, _>("overdue").ok().flatten().unwrap_or(0);
    let unassigned: i64 = pg_row.try_get::<Option<i64>, _>("unassigned").ok().flatten().unwrap_or(0);

    let mut props_out = Map::new();
    for m in &compiled.meta {
        let mut one = Map::new();
        for kind in &m.kinds {
            let col = format!("{}_{}", m.alias, kind);
            let val = match *kind {
                "next" => match pg_row.try_get::<Option<String>, _>(col.as_str()) {
                    Ok(Some(s)) => Value::String(s),
                    _ => Value::Null,
                },
                "sum" | "avg" => match pg_row.try_get::<Option<f64>, _>(col.as_str()) {
                    Ok(Some(f)) => json!(f),
                    _ => Value::Null,
                },
                _ => match pg_row.try_get::<Option<i64>, _>(col.as_str()) {
                    Ok(Some(n)) => json!(n),
                    _ => Value::Null,
                },
            };
            one.insert((*kind).to_string(), val);
        }
        props_out.insert(m.key.clone(), Value::Object(one));
    }

    (
        StatusCode::OK,
        Json(json!({
            "total": total,
            "done": done,
            "completed": done,
            "incomplete": incomplete,
            "overdue": overdue,
            "unassigned": unassigned,
            "today": today,
            "props": props_out,
        })),
    )
        .into_response()
}

// ─── GET /community/api/databases/{id}/chart ─────────────────────────────────

/// Computes chart series data for a saved `chart` view.
/// Mirrors `src/community/handlers/database_chart.php`.
pub async fn database_chart(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(id_str): AxumPath<String>,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let sess = match require_community(
        &state,
        &ctx,
        &headers,
        "community.read",
        "GET /api/databases/{id}/chart",
        false,
        false,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let Some(db_uuid) = parse_uuid_str(&id_str) else {
        return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND);
    };
    let pool = state.db.pool();
    let db_row = match community_db_row(pool, db_uuid).await {
        Ok(Some(r)) => r,
        Ok(None) => return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND),
        Err(e) => return db_err_response(e),
    };
    let perms = match load_user_permissions(pool, &sess.user.role).await {
        Ok(p) => p,
        Err(e) => return db_err_response(e),
    };
    if let Err(resp) =
        db_history_gate(&state, &ctx, &sess.user, &perms, db_row.page_public_id).await
    {
        return resp;
    }

    let schema = community_db_schema_of(Some(&db_row.schema));
    let view_id = query_text(&q, "view", 20);
    let view = community_db_views_of(Some(&db_row.views), &schema)
        .into_iter()
        .find(|v| {
            v.get("id").and_then(Value::as_str) == Some(view_id.as_str())
                && v.get("type").and_then(Value::as_str) == Some("chart")
        });
    let Some(view) = view else {
        return json_reason(
            StatusCode::BAD_REQUEST,
            "차트 뷰를 찾을 수 없습니다",
            "bad_view",
        );
    };

    let from = query_text(&q, "from", 20);
    let to = query_text(&q, "to", 20);
    let owner = query_text(&q, "owner", 64);

    match community_chart_data(
        pool,
        &sess.user,
        &perms,
        &db_row,
        &schema,
        &view,
        &from,
        &to,
        &owner,
    )
    .await
    {
        Ok(result) => (StatusCode::OK, Json(result)).into_response(),
        Err(ChartDataError::InvalidArg(reason)) => json_reason(
            StatusCode::BAD_REQUEST,
            "차트 거르개가 올바르지 않습니다",
            reason,
        ),
        Err(ChartDataError::Db(e)) => db_err_response(e),
    }
}

// ─── PATCH /community/api/pages/{id}/values ──────────────────────────────────

/// Updates one or more database row properties (`due` and/or custom `db:<key>` properties)
/// without bumping `pages.updated_at`, recording immutable `page_property_events`.
/// Mirrors `src/community/handlers/page_values.php`.
pub async fn page_values(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(id_str): AxumPath<String>,
    body_bytes: Bytes,
) -> Response {
    let sess = match require_community(
        &state,
        &ctx,
        &headers,
        "community.write",
        "PATCH /api/pages/{id}/values",
        false,
        true,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let Some(pid) = parse_uuid_str(&id_str) else {
        return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND);
    };
    let body = match parse_json_object(&body_bytes) {
        Ok(m) => m,
        Err(resp) => return resp,
    };
    if !body.contains_key("values") || !body.keys().all(|k| k == "values" || k == "database_id") {
        return bad_req(MSG_BAD_REQUEST);
    }
    let Some(values_map) = body.get("values").and_then(Value::as_object) else {
        return bad_req(MSG_BAD_REQUEST);
    };
    if values_map.is_empty() || values_map.len() > MAX_PROPS {
        return bad_req(MSG_BAD_REQUEST);
    }
    let ctx_db_uuid = match body.get("database_id") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => match parse_uuid_str(s.trim()) {
            Some(u) => Some(u),
            None => return bad_req(MSG_BAD_REQUEST),
        },
        Some(_) => return bad_req(MSG_BAD_REQUEST),
    };

    let pool = state.db.pool();
    let perms = match load_user_permissions(pool, &sess.user.role).await {
        Ok(p) => p,
        Err(e) => return db_err_response(e),
    };
    let (row, _) = match db_history_gate(&state, &ctx, &sess.user, &perms, pid).await {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    if row.deleted_at.is_some() {
        return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND);
    }
    let Some(primary_db_id) = row.database_id else {
        return json_reason(
            StatusCode::BAD_REQUEST,
            "데이터베이스의 행만 속성 값이 있습니다",
            "not_row",
        );
    };
    let mut ctx_multihome_db: Option<(i64, Vec<PropDef>)> = None;
    if let Some(cuuid) = ctx_db_uuid {
        if let Ok(Some(ctx_db)) = community_db_row(pool, cuuid).await {
            if ctx_db.id != primary_db_id {
                let exists_mh: bool = sqlx::query_scalar(
                    "SELECT EXISTS(SELECT 1 FROM community.task_project_placements WHERE page_id = $1 AND database_id = $2)",
                )
                .bind(row.id)
                .bind(ctx_db.id)
                .fetch_one(pool)
                .await
                .unwrap_or(false);
                if !exists_mh {
                    return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND);
                }
                ctx_multihome_db = Some((ctx_db.id, community_db_schema_of(Some(&ctx_db.schema))));
            }
        } else {
            return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND);
        }
    }
    let db_id = primary_db_id;
    let mut mh_section_update: Option<Option<String>> = None;
    if row.external_key.is_some() {
        return json_reason(
            StatusCode::BAD_REQUEST,
            "외부에서 가져온 값은 원본에서 고칩니다",
            "external_readonly",
        );
    }

    let page_id = row.id;
    let page_title = community_target_title(&row.title);
    let auth_u = to_auth_user_from_row(&sess.user);
    let auth_r = to_auth_page_row(&row);
    let (may_change, change_code) = decide_page_change(&auth_u, &auth_r, &perms);
    if !may_change {
        let det = json!({ "page_title": page_title });
        audit_community(
            &state,
            &ctx,
            Some(&sess.user),
            "page.values",
            Some("page"),
            Some(page_id),
            Some(&page_title),
            "deny",
            Some(CODE_NOT_OWNER),
            Some(&det),
            "행 속성 값 변경 거부",
        )
        .await;
        return json_err(StatusCode::FORBIDDEN, MSG_FORBIDDEN);
    }

    let db_schema_raw: Value = match sqlx::query_scalar::<_, Value>(
        "SELECT schema FROM community.databases WHERE id = $1",
    )
    .bind(db_id)
    .fetch_optional(pool)
    .await
    {
        Ok(Some(v)) => v,
        Ok(None) => return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND),
        Err(e) => return db_err_response(e),
    };
    let schema = community_db_schema_of(Some(&db_schema_raw));

    let mut set_map = Map::new();
    let mut del_keys: Vec<String> = Vec::new();
    let mut props_ordered: Vec<(String, PropDef)> = Vec::new();
    let mut due_set = false;
    let mut due_value: Option<String> = None;

    let cur_props_obj = row.properties.as_ref().and_then(Value::as_object);

    for (k, v) in values_map {
        if k == "due" {
            let raw = if let Some(obj) = v.as_object() {
                obj.get("start").unwrap_or(&Value::Null)
            } else {
                v
            };
            if raw.is_null() {
                due_set = true;
                due_value = None;
            } else if let Some(s) = raw.as_str().and_then(clean_day) {
                due_set = true;
                due_value = Some(s);
            } else {
                return json_reason(
                    StatusCode::BAD_REQUEST,
                    "기한 날짜가 올바르지 않습니다",
                    "bad_value",
                );
            }
            continue;
        }
        if k == "section" {
            if let Some((_, ref mh_schema)) = ctx_multihome_db {
                let Some(sec_prop) = find_prop(mh_schema, "section") else {
                    return json_reason(StatusCode::BAD_REQUEST, "없는 속성입니다", "unknown_prop");
                };
                let Ok(clean_opt) = clean_value(sec_prop, v) else {
                    return json_reason(
                        StatusCode::BAD_REQUEST,
                        "「섹션」 값의 모양이 맞지 않습니다",
                        "bad_value",
                    );
                };
                mh_section_update = Some(clean_opt.and_then(|cv| cv.as_str().map(str::to_string)));
                continue;
            }
        }
        let Some(prop) = find_prop(&schema, k) else {
            return json_reason(StatusCode::BAD_REQUEST, "없는 속성입니다", "unknown_prop");
        };
        let Ok(clean_opt) = clean_value(prop, v) else {
            return json_reason(
                StatusCode::BAD_REQUEST,
                &format!("「{}」 값의 모양이 맞지 않습니다", prop.name),
                "bad_value",
            );
        };
        if let Some(ref clean_v) = clean_opt {
            if prop.prop_type == "person" {
                let uname = clean_v.as_str().unwrap_or("");
                match community_db_person_ok(pool, uname, pid).await {
                    Ok(true) => {}
                    Ok(false) => {
                        return json_reason(
                            StatusCode::BAD_REQUEST,
                            "이 행을 볼 수 없는 사람은 넣을 수 없습니다",
                            "person_not_permitted",
                        );
                    }
                    Err(e) => return db_err_response(e),
                }
            }
            if matches!(prop.prop_type.as_str(), "relation" | "file") {
                let before_val = cur_props_obj.and_then(|m| m.get(k));
                match community_db_refs_ok(
                    pool,
                    prop,
                    clean_v,
                    before_val,
                    &row,
                    &sess.user,
                    &perms,
                )
                .await
                {
                    Ok(true) => {}
                    Ok(false) => {
                        return json_reason(
                            StatusCode::BAD_REQUEST,
                            "넣을 수 없는 행이나 파일이 있습니다. 내가 볼 수 있고, 이 행을 읽는 사람도 볼 수 있는 것만 넣습니다",
                            "bad_ref",
                        );
                    }
                    Err(e) => return db_err_response(e),
                }
            }
        }
        props_ordered.push((k.clone(), prop.clone()));
        match clean_opt {
            None => del_keys.push(k.clone()),
            Some(cv) => {
                set_map.insert(k.clone(), cv);
            }
        }
    }

    let due_naive = match due_value.as_deref() {
        Some(s) => NaiveDate::parse_from_str(s, "%Y-%m-%d").ok(),
        None => None,
    };

    let mut tx = match pool.begin().await {
        Ok(t) => t,
        Err(e) => return db_err_response(e),
    };

    let locked_db_schema: Value = match sqlx::query_scalar::<_, Value>(
        "SELECT schema FROM community.databases WHERE id = $1 FOR UPDATE",
    )
    .bind(db_id)
    .fetch_optional(&mut *tx)
    .await
    {
        Ok(Some(s)) => s,
        Ok(None) => {
            let _ = tx.rollback().await;
            return json_reason(
                StatusCode::CONFLICT,
                "속성이 변경되었습니다. 새로 고친 뒤 다시 시도하세요",
                "changed",
            );
        }
        Err(e) => {
            let _ = tx.rollback().await;
            return db_err_response(e);
        }
    };
    if community_db_schema_of(Some(&locked_db_schema)) != schema {
        let _ = tx.rollback().await;
        return json_reason(
            StatusCode::CONFLICT,
            "속성이 변경되었습니다. 새로 고친 뒤 다시 시도하세요",
            "changed",
        );
    }

    for (key, prop) in &props_ordered {
        if prop.depends == Some(true) {
            let rep = set_map.get(key).cloned().unwrap_or_else(|| json!([]));
            match community_dependency_ok(&mut *tx, db_id, key, Some(pid), Some(&rep)).await {
                Ok(true) => {}
                Ok(false) => {
                    let _ = tx.rollback().await;
                    return json_reason(
                        StatusCode::BAD_REQUEST,
                        "선후행 관계가 순환하거나 깊이 한도를 넘습니다",
                        "dependency_cycle",
                    );
                }
                Err(e) => {
                    let _ = tx.rollback().await;
                    return db_err_response(e);
                }
            }
        }
    }

    #[derive(FromRow)]
    struct LockedPageRow {
        properties: Option<Value>,
        due_date: Option<NaiveDate>,
    }
    let cur = match sqlx::query_as::<_, LockedPageRow>(
        "SELECT properties, due_date FROM community.pages \
          WHERE id = $1 AND deleted_at IS NULL AND database_id = $2 \
          FOR UPDATE",
    )
    .bind(page_id)
    .bind(db_id)
    .fetch_optional(&mut *tx)
    .await
    {
        Ok(Some(c)) => c,
        Ok(None) => {
            let _ = tx.rollback().await;
            return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND);
        }
        Err(e) => {
            let _ = tx.rollback().await;
            return db_err_response(e);
        }
    };

    let fresh = match community_page_row_nodoc(pool, pid, &sess.user).await {
        Ok(Some(f)) => f,
        Ok(None) => {
            let _ = tx.rollback().await;
            return json_err(StatusCode::FORBIDDEN, MSG_FORBIDDEN);
        }
        Err(e) => {
            let _ = tx.rollback().await;
            return db_err_response(e);
        }
    };
    if !decide_page_change(&auth_u, &to_auth_page_row(&fresh), &perms).0 {
        let _ = tx.rollback().await;
        return json_err(StatusCode::FORBIDDEN, MSG_FORBIDDEN);
    }

    let mut mh_prev_sec: Option<String> = None;
    if let Some(ref mh_sec) = mh_section_update {
        if let Some((mh_db_id, _)) = ctx_multihome_db {
            mh_prev_sec = sqlx::query_scalar(
                "SELECT section_value FROM community.task_project_placements WHERE page_id = $1 AND database_id = $2",
            )
            .bind(page_id)
            .bind(mh_db_id)
            .fetch_optional(&mut *tx)
            .await
            .ok()
            .flatten()
            .flatten();
            if sqlx::query(
                "UPDATE community.task_project_placements SET section_value = $3 WHERE page_id = $1 AND database_id = $2",
            )
            .bind(page_id)
            .bind(mh_db_id)
            .bind(mh_sec)
            .execute(&mut *tx)
            .await
            .is_err()
            {
                let _ = tx.rollback().await;
                return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
            }
        }
    }

    let before_map = cur
        .properties
        .as_ref()
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let set_val = Value::Object(set_map.clone());
    let after_props: Option<Value> = if !set_map.is_empty() || !del_keys.is_empty() || due_set {
        match sqlx::query_scalar::<_, Option<Value>>(
            "UPDATE community.pages \
                SET properties = (coalesce(properties, '{}'::jsonb) || $1::jsonb) - $2::text[], \
                    due_date = CASE WHEN $3 THEN $4::date ELSE due_date END \
              WHERE id = $5 \
             RETURNING properties",
        )
        .bind(&set_val)
        .bind(&del_keys)
        .bind(due_set)
        .bind(due_naive)
        .bind(page_id)
        .fetch_optional(&mut *tx)
        .await
        {
            Ok(v) => v.flatten(),
            Err(e) => {
                let _ = tx.rollback().await;
                return db_err_response(e);
            }
        }
    } else {
        cur.properties.clone()
    };

    let mut changed: Vec<String> = Vec::new();
    let cur_due_str = cur.due_date.map(|d| d.format("%Y-%m-%d").to_string());
    if due_set && cur_due_str != due_value {
        if let Err(e) = community_insert_property_event(
            &mut *tx,
            page_id,
            "due",
            cur_due_str.as_deref(),
            due_value.as_deref(),
            sess.user.id,
        )
        .await
        {
            let _ = tx.rollback().await;
            return db_err_response(e);
        }
        changed.push("기한".to_string());
    }

    for (k, prop) in &props_ordered {
        let from = before_map.get(k);
        let to = set_map.get(k);
        if canon_json(from) == canon_json(to) {
            continue;
        }
        let from_text = display_value(prop, from);
        let to_text = display_value(prop, to);
        if let Err(e) = community_insert_property_event(
            &mut *tx,
            page_id,
            &format!("db:{k}"),
            from_text.as_deref(),
            to_text.as_deref(),
            sess.user.id,
        )
        .await
        {
            let _ = tx.rollback().await;
            return db_err_response(e);
        }
        changed.push(prop.name.clone());
    }

    if let Err(e) = tx.commit().await {
        return db_err_response(e);
    }

    let mut triggered_rules = Vec::new();
    let mut final_props = after_props.clone();
    if let Some(ref mh_sec) = mh_section_update {
        if let Some((mh_db_id, _)) = ctx_multihome_db {
            if mh_prev_sec.as_deref().unwrap_or("").trim() != mh_sec.as_deref().unwrap_or("").trim() {
                triggered_rules = crate::project_rules_handlers::run_matching_project_rules(
                    pool,
                    pid,
                    &sess.user,
                    &perms,
                    crate::project_rules_handlers::RuleEvent::SectionChanged {
                        database_id: mh_db_id,
                        old_section: mh_prev_sec.as_deref(),
                        new_section: mh_sec.as_deref(),
                    },
                )
                .await;
            }
        }
    } else if props_ordered.iter().any(|(k, _)| k == SECTION_KEY) {
        let old_sec = before_map.get(SECTION_KEY).and_then(Value::as_str).map(str::to_string);
        let new_sec = after_props
            .as_ref()
            .and_then(Value::as_object)
            .and_then(|m| m.get(SECTION_KEY))
            .and_then(Value::as_str)
            .map(str::to_string);
        if old_sec.as_deref().unwrap_or("").trim() != new_sec.as_deref().unwrap_or("").trim() {
            triggered_rules = crate::project_rules_handlers::run_matching_project_rules(
                pool,
                pid,
                &sess.user,
                &perms,
                crate::project_rules_handlers::RuleEvent::SectionChanged {
                    database_id: db_id,
                    old_section: old_sec.as_deref(),
                    new_section: new_sec.as_deref(),
                },
            )
            .await;
            if !triggered_rules.is_empty() {
                if let Ok(Some(refreshed)) = sqlx::query_scalar::<_, Option<Value>>(
                    "SELECT properties FROM community.pages WHERE id = $1",
                )
                .bind(page_id)
                .fetch_optional(pool)
                .await
                {
                    final_props = refreshed;
                }
            }
        }
    }

    if !changed.is_empty() {
        let det = json!({
            "page_title": page_title,
            "granted_by": change_code,
            "changed": changed,
        });
        audit_community(
            &state,
            &ctx,
            Some(&sess.user),
            "page.values",
            Some("page"),
            Some(page_id),
            Some(&page_title),
            "allow",
            Some(change_code),
            Some(&det),
            "행 속성 값 변경",
        )
        .await;
    }

    let visible_vals = match community_db_values_visible(
        pool,
        &schema,
        final_props.as_ref(),
        &sess.user,
        &perms,
        None,
    )
    .await
    {
        Ok(v) => v,
        Err(e) => return db_err_response(e),
    };

    (
        StatusCode::OK,
        Json(json!({
            "values": visible_vals,
            "changed": changed,
            "triggered_rules": triggered_rules,
        })),
    )
        .into_response()
}

// ─── Unit Tests ──────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_query_int_clamps_and_defaults() {
        assert_eq!(parse_query_int(None, 1, 1, 100), 1);
        assert_eq!(parse_query_int(Some(""), 5, 1, 100), 5);
        assert_eq!(parse_query_int(Some("abc"), 5, 1, 100), 5);
        assert_eq!(parse_query_int(Some("-10"), 5, 0, 100), 0);
        assert_eq!(parse_query_int(Some("500"), 5, 1, 100), 100);
        assert_eq!(parse_query_int(Some("42"), 5, 1, 100), 42);
    }

    #[test]
    fn target_title_truncates_utf8_at_30_chars() {
        let s = "가나다라마바사아자차카타파하가나다라마바사아자차카타파하12345";
        let truncated = community_target_title(s);
        assert_eq!(truncated.chars().count(), 30);
        assert_eq!(community_target_title("짧은 제목"), "짧은 제목");
    }

    #[test]
    fn decode_filter_or_sort_accepts_object_and_array_rejects_scalar() {
        let mut q = HashMap::new();
        assert!(decode_filter_or_sort_param(&q, "filter").unwrap().is_none());

        q.insert(
            "filter".to_string(),
            r#"{"and":[{"prop":"status","op":"eq","value":"todo"}]}"#.to_string(),
        );
        assert!(decode_filter_or_sort_param(&q, "filter").unwrap().is_some());

        q.insert("sort".to_string(), r#"[{"prop":"due","dir":"asc"}]"#.to_string());
        assert!(decode_filter_or_sort_param(&q, "sort").unwrap().is_some());

        q.insert("filter".to_string(), r#""scalar""#.to_string());
        assert!(decode_filter_or_sort_param(&q, "filter").is_err());

        q.insert("filter".to_string(), "{bad".to_string());
        assert!(decode_filter_or_sort_param(&q, "filter").is_err());
    }

    #[test]
    fn parse_json_object_requires_object() {
        assert!(parse_json_object(&Bytes::from_static(br#"{"a":1}"#)).is_ok());
        assert!(parse_json_object(&Bytes::from_static(br#"[1,2]"#)).is_err());
        assert!(parse_json_object(&Bytes::from_static(br#"not json"#)).is_err());
    }
}

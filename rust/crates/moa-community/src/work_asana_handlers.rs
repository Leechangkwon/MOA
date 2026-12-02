//! Asana 워크플로 업무 UX(`M1`~`M3`) 전용 핸들러 및 멱등·종속성·협업자 헬퍼.
//!
//! 권한 불변식(`SECURITY C:R-15~17`):
//! - 협업 참여자(`task_collaborators`), 멀티홈(`task_project_placements`), 개인 섹션(`user_task_sections`)은
//!   읽기·쓰기 권한을 새로 부여하지 않는다.
//! - 모든 목록·수신함·홈 위젯·지식·일괄 실행은 보는 사람의 `community_authz` / `community_search_pages_where` 로 거른다.
//! - `project_messages` 는 논리 삭제(`deleted_at`)만 수행한다.

use std::collections::{HashMap, HashSet, VecDeque};

use axum::body::Bytes;
use axum::extract::{Extension, Path as AxumPath, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use chrono::{DateTime, Duration, NaiveDate, Utc};
use serde::Deserialize;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use sqlx::{FromRow, Postgres, QueryBuilder, Transaction};
use uuid::Uuid;

use moa_core::search_text::index_text;
use moa_core::RequestContext;
use moa_db::models::UserRow;

use crate::comments_notify::community_notify;
use crate::context::{
    audit_community, bad_req, clean_opt_text, json_err, parse_uuid_str, require_community,
    CommunityState,
};
use crate::db_props::{
    canon_json, community_db_row, community_db_values_out,
    community_user_by_name, find_prop, project_section_prop, to_auth_page_row,
    to_auth_user_from_row,
};
use crate::shared_sql::{
    community_authz, community_insert_property_event, community_next_position, community_page_row,
    community_page_row_by_id, community_page_row_nodoc, community_page_rows_nodoc,
    community_rewrite_derived, community_search_pages_where, doc, effective_share_viewer_id,
    load_user_permissions, push_share_rank_join, PageRow,
};

const MAX_COLLABORATORS: i64 = 50;
const MAX_MY_TASK_SECTIONS: i64 = 50;
const MAX_PROJECTS_PER_TASK: i64 = 20;
const MAX_DEPENDENCIES_PER_TASK: i64 = 30;
const MAX_BULK_TASKS: usize = 100;

pub const DEFAULT_MY_TASK_SECTIONS: &[(&str, &str)] = &[
    ("recent", "최근 배정된 작업"),
    ("today", "오늘 할 일"),
    ("next_week", "다음 주에 할 일"),
    ("later", "나중에 할 일"),
];

// ─────────────────────────────────────────────────────────────────────────────
// 1. X-Idempotency-Key & 협업자 알림 공유 헬퍼
// ─────────────────────────────────────────────────────────────────────────────

/// 요청 헤더의 `X-Idempotency-Key` 를 UUID 로 파싱한다. 없으면 `Ok(None)`, 형식이 잘못되면 `400`.
pub fn extract_idempotency_key(headers: &HeaderMap) -> Result<Option<Uuid>, Response> {
    let Some(raw) = headers.get("x-idempotency-key") else {
        return Ok(None);
    };
    let Ok(s) = raw.to_str() else {
        return Err(bad_req("X-Idempotency-Key 형식이 올바르지 않습니다"));
    };
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    match Uuid::parse_str(trimmed) {
        Ok(u) => Ok(Some(u)),
        Err(_) => Err(bad_req("X-Idempotency-Key 는 UUID 형식이어야 합니다")),
    }
}

/// 정규 JSON 또는 원문 바이트에 대한 SHA-256 64자리 16진수 해시를 계산한다.
pub fn request_body_hash(val: &Value) -> String {
    let canonical = canon_json(Some(val));
    let mut hasher = Sha256::new();
    hasher.update(canonical.as_bytes());
    hex::encode(hasher.finalize())
}

/// 기존 멱등성 키를 조회해 동일 요청이면 저장된 응답을 재전송하고, 본문이 다르면 `409 Conflict` 를 돌려준다.
pub async fn idempotency_check(
    pool: &sqlx::PgPool,
    user_id: i64,
    endpoint: &str,
    idem_key: Uuid,
    req_hash: &str,
) -> Result<Option<Response>, sqlx::Error> {
    #[derive(FromRow)]
    struct IdemRow {
        request_hash: String,
        status_code: i32,
        response_body: Value,
    }
    let existing = sqlx::query_as::<_, IdemRow>(
        "SELECT request_hash, status_code, response_body \
           FROM community.idempotency_keys \
          WHERE user_id = $1 AND endpoint = $2 AND idem_key = $3",
    )
    .bind(user_id)
    .bind(endpoint)
    .bind(idem_key)
    .fetch_optional(pool)
    .await?;

    let Some(row) = existing else {
        return Ok(None);
    };
    if row.request_hash != req_hash {
        return Ok(Some(json_err(
            StatusCode::CONFLICT,
            "같은 요청 키로 다른 내용을 보냈습니다",
        )));
    }
    let status = StatusCode::from_u16(row.status_code as u16).unwrap_or(StatusCode::OK);
    Ok(Some((status, Json(row.response_body)).into_response()))
}

/// 멱등성 응답을 저장한다(동시 충돌 시 무시).
pub async fn idempotency_store(
    pool: &sqlx::PgPool,
    user_id: i64,
    endpoint: &str,
    idem_key: Uuid,
    req_hash: &str,
    status_code: StatusCode,
    response_body: &Value,
) {
    let _ = sqlx::query(
        "INSERT INTO community.idempotency_keys \
         (user_id, endpoint, idem_key, request_hash, status_code, response_body) \
         VALUES ($1, $2, $3, $4, $5, $6) \
         ON CONFLICT (user_id, endpoint, idem_key) DO NOTHING",
    )
    .bind(user_id)
    .bind(endpoint)
    .bind(idem_key)
    .bind(req_hash)
    .bind(i32::from(status_code.as_u16()))
    .bind(response_body)
    .execute(pool)
    .await;
}

/// 작업의 협업 참여자 중 여전히 읽을 수 있고 제외 대상이 아닌 사용자에게 알림을 보낸다.
pub async fn notify_collaborators(
    pool: &sqlx::PgPool,
    page: &PageRow,
    actor_id: i64,
    kind: &str,
    comment_id: Option<i64>,
    already_notified: &HashSet<i64>,
) {
    let collab_ids: Vec<i64> = match sqlx::query_scalar(
        "SELECT user_id FROM community.task_collaborators WHERE page_id = $1",
    )
    .bind(page.id)
    .fetch_all(pool)
    .await
    {
        Ok(v) => v,
        Err(_) => return,
    };
    for uid in collab_ids {
        if uid == actor_id || already_notified.contains(&uid) {
            continue;
        }
        let Ok(Some(target_user)) = sqlx::query_as::<_, UserRow>(
            "SELECT id, username, password_hash, role, team_id, is_active, failed_count, \
                    locked_until, created_at, expires_at, mfa_secret, mfa_enabled, mfa_last_step, \
                    updated_at, must_change_password, mfa_setup_required, mfa_recovery_required, \
                    password_changed_at, temp_password_issued_at, display_name, high_contrast, invited_account \
               FROM public.users WHERE id = $1 AND is_active = true",
        )
        .bind(uid)
        .fetch_optional(pool)
        .await
        else {
            continue;
        };
        let Ok(Some(row_for_target)) = community_page_row_nodoc(pool, page.public_id, &target_user).await else {
            continue;
        };
        let (can_read, reason) = community_authz::decide_page_read(&target_user, &row_for_target);
        if can_read && reason != "admin_all" && reason != "board_moderator" {
            let _ = community_notify(
                pool,
                uid,
                kind,
                Some(actor_id),
                Some(page.id),
                comment_id,
                None,
                None,
            )
            .await;
        }
    }
}

/// 페이지에 등록된 협업 참여자 목록(읽기 가능한 활성화 사용자)을 반환한다.
pub async fn load_collaborators_json(pool: &sqlx::PgPool, page_id: i64) -> Vec<Value> {
    #[derive(FromRow)]
    struct CollabRow {
        username: String,
        display_name: Option<String>,
        added_at: DateTime<Utc>,
    }
    let rows = sqlx::query_as::<_, CollabRow>(
        "SELECT u.username, u.display_name, c.added_at \
           FROM community.task_collaborators c \
           JOIN public.users u ON u.id = c.user_id \
          WHERE c.page_id = $1 AND u.is_active = true \
          ORDER BY c.added_at ASC, u.id ASC",
    )
    .bind(page_id)
    .fetch_all(pool)
    .await
    .unwrap_or_default();

    rows.into_iter()
        .map(|r| {
            json!({
                "username": r.username,
                "display_name": r.display_name.unwrap_or_else(|| r.username.clone()),
                "added_at": r.added_at,
            })
        })
        .collect()
}

/// 보는 사람이 읽을 수 있는 작업의 소속 프로젝트 목록(주 소속 DB + 멀티홈 배치)을 반환한다.
pub async fn load_visible_task_projects_json(
    pool: &sqlx::PgPool,
    page: &PageRow,
    viewer: &UserRow,
) -> Vec<Value> {
    #[derive(FromRow)]
    struct PlacementDbRow {
        #[allow(dead_code)]
        db_id: i64,
        db_public_id: Uuid,
        project_page_id: i64,
        project_public_id: Uuid,
        project_title: String,
        color: Option<String>,
        section_value: Option<String>,
        position: i32,
        is_primary: bool,
    }
    let rows = sqlx::query_as::<_, PlacementDbRow>(
        "SELECT d.id AS db_id, d.public_id AS db_public_id, \
                dp.id AS project_page_id, dp.public_id AS project_public_id, \
                dp.title AS project_title, d.color, \
                NULL::text AS section_value, 0::int AS position, true AS is_primary \
           FROM community.databases d \
           JOIN community.pages dp ON dp.id = d.page_id \
          WHERE d.id = $1 AND dp.deleted_at IS NULL \
         UNION ALL \
         SELECT d.id AS db_id, d.public_id AS db_public_id, \
                dp.id AS project_page_id, dp.public_id AS project_public_id, \
                dp.title AS project_title, d.color, \
                tp.section_value, tp.position, false AS is_primary \
           FROM community.task_project_placements tp \
           JOIN community.databases d ON d.id = tp.database_id \
           JOIN community.pages dp ON dp.id = d.page_id \
          WHERE tp.page_id = $2 AND d.id IS DISTINCT FROM $1 AND dp.deleted_at IS NULL \
          ORDER BY is_primary DESC, db_id ASC",
    )
    .bind(page.database_id)
    .bind(page.id)
    .fetch_all(pool)
    .await
    .unwrap_or_default();

    if rows.is_empty() {
        return Vec::new();
    }
    let p_ids: Vec<i64> = rows.iter().map(|r| r.project_page_id).collect();
    let readable = community_page_rows_nodoc(pool, &p_ids, viewer)
        .await
        .unwrap_or_default();
    let allowed: HashSet<i64> = readable
        .into_iter()
        .filter(|pr| {
            let (ok, code) = community_authz::decide_page_read(viewer, pr);
            ok && code != "admin_all" && code != "board_moderator"
        })
        .map(|pr| pr.id)
        .collect();

    let mut primary_section = page
        .properties
        .as_ref()
        .and_then(|v| v.get("section"))
        .and_then(Value::as_str)
        .map(str::to_string);
    if primary_section.as_deref().is_some_and(str::is_empty) {
        primary_section = None;
    }

    rows.into_iter()
        .filter(|r| allowed.contains(&r.project_page_id))
        .map(|r| {
            json!({
                "database_id": r.db_public_id,
                "project_id": r.project_public_id,
                "title": r.project_title,
                "color": crate::shared_sql::community_project_color(r.project_page_id, r.color.as_deref()),
                "section": if r.is_primary { primary_section.clone() } else { r.section_value },
                "position": r.position,
                "is_primary": r.is_primary,
            })
        })
        .collect()
}

/// 작업의 선행·후행 종속 관계를 보는 사람 권한으로 걸러 반환한다.
pub async fn load_visible_dependencies_json(
    pool: &sqlx::PgPool,
    page: &PageRow,
    viewer: &UserRow,
) -> Value {
    #[derive(FromRow)]
    struct DepRow {
        other_id: i64,
        other_public_id: Uuid,
        other_title: String,
        other_status: Option<String>,
        other_due: Option<NaiveDate>,
        other_start: Option<NaiveDate>,
        dep_type: String,
        lag_days: i32,
    }
    let preds = sqlx::query_as::<_, DepRow>(
        "SELECT o.id AS other_id, o.public_id AS other_public_id, o.title AS other_title, \
                o.status AS other_status, o.due_date AS other_due, o.start_date AS other_start, \
                td.dep_type, td.lag_days \
           FROM community.task_dependencies td \
           JOIN community.pages o ON o.id = td.predecessor_id \
          WHERE td.task_id = $1 AND o.deleted_at IS NULL \
          ORDER BY td.created_at ASC",
    )
    .bind(page.id)
    .fetch_all(pool)
    .await
    .unwrap_or_default();

    let succs = sqlx::query_as::<_, DepRow>(
        "SELECT o.id AS other_id, o.public_id AS other_public_id, o.title AS other_title, \
                o.status AS other_status, o.due_date AS other_due, o.start_date AS other_start, \
                td.dep_type, td.lag_days \
           FROM community.task_dependencies td \
           JOIN community.pages o ON o.id = td.task_id \
          WHERE td.predecessor_id = $1 AND o.deleted_at IS NULL \
          ORDER BY td.created_at ASC",
    )
    .bind(page.id)
    .fetch_all(pool)
    .await
    .unwrap_or_default();

    let mut all_ids: Vec<i64> = preds.iter().chain(succs.iter()).map(|r| r.other_id).collect();
    all_ids.sort_unstable();
    all_ids.dedup();
    let readable = community_page_rows_nodoc(pool, &all_ids, viewer)
        .await
        .unwrap_or_default();
    let allowed: HashSet<i64> = readable
        .into_iter()
        .filter(|pr| {
            let (ok, code) = community_authz::decide_page_read(viewer, pr);
            ok && code != "admin_all" && code != "board_moderator"
        })
        .map(|pr| pr.id)
        .collect();

    let to_arr = |list: Vec<DepRow>| -> Vec<Value> {
        list.into_iter()
            .filter(|r| allowed.contains(&r.other_id))
            .map(|r| {
                json!({
                    "id": r.other_public_id,
                    "title": r.other_title,
                    "status": r.other_status,
                    "due": r.other_due,
                    "start": r.other_start,
                    "dep_type": r.dep_type,
                    "lag_days": r.lag_days,
                })
            })
            .collect()
    };

    json!({
        "predecessors": to_arr(preds),
        "successors": to_arr(succs),
    })
}

// ─────────────────────────────────────────────────────────────────────────────
// 2. 종속 관계 순환 검사 & 완충일 기반 후속 자동 이동 (CPM)
// ─────────────────────────────────────────────────────────────────────────────

/// `(task_id -> predecessor_id)` 추가 시 순환이 생기는지 재귀 CTE 로 검사한다.
pub async fn would_create_dependency_cycle(
    tx: &mut Transaction<'_, Postgres>,
    task_id: i64,
    predecessor_id: i64,
) -> Result<bool, sqlx::Error> {
    if task_id == predecessor_id {
        return Ok(true);
    }
    let has_path: bool = sqlx::query_scalar(
        "WITH RECURSIVE reach AS ( \
             SELECT $1::bigint AS node_id \
             UNION \
             SELECT td.task_id \
               FROM community.task_dependencies td \
               JOIN reach r ON td.predecessor_id = r.node_id \
         ) \
         SELECT EXISTS(SELECT 1 FROM reach WHERE node_id = $2)",
    )
    .bind(task_id)
    .bind(predecessor_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(has_path)
}

/// 단일 `(pred, succ, dep_type, lag_days)` 규칙에 따라 후속 작업의 새 `(start, due)` 를 계산한다.
/// 이동이 필요 없으면 `None` 을 돌려준다.
pub fn calc_shifted_dates(
    pred_start: Option<NaiveDate>,
    pred_due: Option<NaiveDate>,
    succ_start: Option<NaiveDate>,
    succ_due: Option<NaiveDate>,
    dep_type: &str,
    lag_days: i32,
) -> Option<(Option<NaiveDate>, Option<NaiveDate>)> {
    let p_end = pred_due.or(pred_start)?;
    let p_begin = pred_start.or(pred_due)?;

    let s_begin_cur = succ_start.or(succ_due);
    let s_end_cur = succ_due.or(succ_start);
    let dur_days = match (s_begin_cur, s_end_cur) {
        (Some(a), Some(b)) if b >= a => (b - a).num_days(),
        _ => 0,
    };
    let lag = Duration::days(i64::from(lag_days));

    match dep_type {
        "FS" => {
            let min_start = p_end + Duration::days(1) + lag;
            match s_begin_cur {
                Some(cur_s) if cur_s >= min_start => None,
                Some(_) => Some((
                    if succ_start.is_some() { Some(min_start) } else { None },
                    Some(min_start + Duration::days(dur_days)),
                )),
                None => Some((Some(min_start), Some(min_start))),
            }
        }
        "SS" => {
            let min_start = p_begin + lag;
            match s_begin_cur {
                Some(cur_s) if cur_s >= min_start => None,
                Some(_) => Some((
                    if succ_start.is_some() { Some(min_start) } else { None },
                    Some(min_start + Duration::days(dur_days)),
                )),
                None => Some((Some(min_start), Some(min_start))),
            }
        }
        "FF" => {
            let min_due = p_end + lag;
            match s_end_cur {
                Some(cur_d) if cur_d >= min_due => None,
                Some(_) => {
                    let new_start = if succ_start.is_some() {
                        Some(min_due - Duration::days(dur_days))
                    } else {
                        None
                    };
                    Some((new_start, Some(min_due)))
                }
                None => Some((None, Some(min_due))),
            }
        }
        "SF" => {
            let min_due = p_begin + lag;
            match s_end_cur {
                Some(cur_d) if cur_d >= min_due => None,
                Some(_) => {
                    let new_start = if succ_start.is_some() {
                        Some(min_due - Duration::days(dur_days))
                    } else {
                        None
                    };
                    Some((new_start, Some(min_due)))
                }
                None => Some((None, Some(min_due))),
            }
        }
        _ => None,
    }
}

/// 선행 작업의 날짜가 바뀐 뒤 후속 작업 일정을 BFS 로 연쇄 보정한다.
pub async fn auto_shift_successors_in_tx(
    tx: &mut Transaction<'_, Postgres>,
    root_page_id: i64,
    root_start: Option<NaiveDate>,
    root_due: Option<NaiveDate>,
    actor_id: i64,
) -> Result<usize, sqlx::Error> {
    #[derive(FromRow)]
    struct EdgeRow {
        task_id: i64,
        dep_type: String,
        lag_days: i32,
        start_date: Option<NaiveDate>,
        due_date: Option<NaiveDate>,
    }
    let mut queue: VecDeque<(i64, Option<NaiveDate>, Option<NaiveDate>)> = VecDeque::new();
    queue.push_back((root_page_id, root_start, root_due));
    let mut visited: HashMap<i64, usize> = HashMap::new();
    let mut shifted_count = 0usize;

    while let Some((pred_id, p_start, p_due)) = queue.pop_front() {
        let edges = sqlx::query_as::<_, EdgeRow>(
            "SELECT td.task_id, td.dep_type, td.lag_days, s.start_date, s.due_date \
               FROM community.task_dependencies td \
               JOIN community.pages s ON s.id = td.task_id \
              WHERE td.predecessor_id = $1 AND s.deleted_at IS NULL",
        )
        .bind(pred_id)
        .fetch_all(&mut **tx)
        .await?;

        for e in edges {
            let hops = visited.entry(e.task_id).or_insert(0);
            if *hops >= 10 {
                continue;
            }
            let Some((new_s, new_d)) =
                calc_shifted_dates(p_start, p_due, e.start_date, e.due_date, &e.dep_type, e.lag_days)
            else {
                continue;
            };
            if new_s == e.start_date && new_d == e.due_date {
                continue;
            }
            sqlx::query(
                "UPDATE community.pages SET start_date = $1, due_date = $2 WHERE id = $3",
            )
            .bind(new_s)
            .bind(new_d)
            .bind(e.task_id)
            .execute(&mut **tx)
            .await?;

            if new_s != e.start_date {
                let f = e.start_date.map(|d| d.to_string());
                let t = new_s.map(|d| d.to_string());
                let _ = community_insert_property_event(
                    &mut **tx,
                    e.task_id,
                    "start",
                    f.as_deref(),
                    t.as_deref(),
                    actor_id,
                )
                .await;
            }
            if new_d != e.due_date {
                let f = e.due_date.map(|d| d.to_string());
                let t = new_d.map(|d| d.to_string());
                let _ = community_insert_property_event(
                    &mut **tx,
                    e.task_id,
                    "due",
                    f.as_deref(),
                    t.as_deref(),
                    actor_id,
                )
                .await;
            }
            *hops += 1;
            shifted_count += 1;
            queue.push_back((e.task_id, new_s, new_d));
        }
    }
    Ok(shifted_count)
}

// ─────────────────────────────────────────────────────────────────────────────
// 3. M1: 협업 참여자 & 업무 홈 위젯
// ─────────────────────────────────────────────────────────────────────────────

/// `PUT /community/api/pages/{id}/collaborators/{username}` — 작업 협업 참여자 추가.
pub async fn put_collaborator(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath((id_str, username)): AxumPath<(String, String)>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.write",
        "PUT /api/pages/{id}/collaborators/{username}",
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
        return json_err(StatusCode::NOT_FOUND, "작업을 찾을 수 없습니다");
    };
    let pool = state.db.pool();
    let page = match community_page_row_nodoc(pool, public_id, &session.user).await {
        Ok(Some(r)) => r,
        Ok(None) => return json_err(StatusCode::NOT_FOUND, "작업을 찾을 수 없습니다"),
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };
    let (can_edit, reason) = community_authz::decide_page_change(&session.user, &page);
    if !can_edit {
        return json_err(StatusCode::FORBIDDEN, reason);
    }

    let uname = username.trim().to_lowercase();
    let Some(target) = community_user_by_name(pool, &uname).await.ok().flatten() else {
        return json_err(StatusCode::NOT_FOUND, "사용자를 찾을 수 없습니다");
    };
    if !target.is_active {
        return bad_req("비활성 사용자는 협업 참여자로 넣을 수 없습니다");
    }

    let target_page = match community_page_row_nodoc(pool, public_id, &target).await {
        Ok(Some(r)) => r,
        _ => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };
    let (target_can_read, read_reason) = community_authz::decide_page_read(&target, &target_page);
    if !target_can_read || read_reason == "admin_all" || read_reason == "board_moderator" {
        return bad_req("이 작업을 볼 권한이 없는 사용자는 참여자로 넣을 수 없습니다");
    }

    let cnt: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM community.task_collaborators WHERE page_id = $1",
    )
    .bind(page.id)
    .fetch_one(pool)
    .await
    .unwrap_or(0);
    if cnt >= MAX_COLLABORATORS {
        return bad_req("협업 참여자는 한 작업에 최대 50명까지 둘 수 있습니다");
    }

    if sqlx::query(
        "INSERT INTO community.task_collaborators (page_id, user_id, added_by) \
         VALUES ($1, $2, $3) \
         ON CONFLICT (page_id, user_id) DO NOTHING",
    )
    .bind(page.id)
    .bind(target.id)
    .bind(session.user.id)
    .execute(pool)
    .await
    .is_err()
    {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    if target.id != session.user.id {
        let _ = community_notify(
            pool,
            target.id,
            "collaborator",
            Some(session.user.id),
            Some(page.id),
            None,
            None,
            None,
        )
        .await;
    }

    audit_community(
        &state,
        &ctx,
        Some(&session.user),
        "page.collaborator.add",
        Some("page"),
        Some(page.id),
        Some(&page.title),
        "allow",
        None,
        Some(&json!({ "target": target.username })),
        "협업 참여자 추가",
    )
    .await;

    let collaborators = load_collaborators_json(pool, page.id).await;
    (StatusCode::OK, Json(json!({ "collaborators": collaborators }))).into_response()
}

/// `DELETE /community/api/pages/{id}/collaborators/{username}` — 작업 협업 참여자 제거.
pub async fn delete_collaborator(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath((id_str, username)): AxumPath<(String, String)>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.write",
        "DELETE /api/pages/{id}/collaborators/{username}",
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
        return json_err(StatusCode::NOT_FOUND, "작업을 찾을 수 없습니다");
    };
    let pool = state.db.pool();
    let page = match community_page_row_nodoc(pool, public_id, &session.user).await {
        Ok(Some(r)) => r,
        Ok(None) => return json_err(StatusCode::NOT_FOUND, "작업을 찾을 수 없습니다"),
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };
    let (can_edit, reason) = community_authz::decide_page_change(&session.user, &page);
    if !can_edit && session.user.username != username.trim() {
        return json_err(StatusCode::FORBIDDEN, reason);
    }

    let uname = username.trim().to_lowercase();
    let Some(target) = community_user_by_name(pool, &uname).await.ok().flatten() else {
        return json_err(StatusCode::NOT_FOUND, "사용자를 찾을 수 없습니다");
    };

    if sqlx::query(
        "DELETE FROM community.task_collaborators WHERE page_id = $1 AND user_id = $2",
    )
    .bind(page.id)
    .bind(target.id)
    .execute(pool)
    .await
    .is_err()
    {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    let collaborators = load_collaborators_json(pool, page.id).await;
    (StatusCode::OK, Json(json!({ "collaborators": collaborators }))).into_response()
}

/// `GET /community/api/work/home-widgets` — 업무 홈 위임 작업(내가 배정한 작업) 및 요약 위젯.
pub async fn home_widgets(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.read",
        "GET /api/work/home-widgets",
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

    #[derive(FromRow)]
    struct DelegatedRow {
        public_id: Uuid,
        title: String,
        status: Option<String>,
        due_date: Option<NaiveDate>,
        work_item_type: String,
        approval_state: Option<String>,
        assignee_username: Option<String>,
        assignee_display_name: Option<String>,
        db_row_page_id: Option<i64>,
        db_row_page_public_id: Option<Uuid>,
        db_row_title: Option<String>,
    }

    let mut qb: QueryBuilder<'_, Postgres> = QueryBuilder::new(
        "SELECT p.public_id, p.title, p.status, p.due_date, p.work_item_type, p.approval_state, \
                assignee.username AS assignee_username, assignee.display_name AS assignee_display_name, \
                dbpage.id AS db_row_page_id, dbpage.public_id AS db_row_page_public_id, \
                dbpage.title AS db_row_title \
           FROM community.pages p \
           JOIN community.spaces s ON s.id = p.space_id \
           LEFT JOIN public.users owner ON owner.id = s.owner_user_id \
           LEFT JOIN public.users assignee ON assignee.id = p.assignee_id \
           LEFT JOIN community.spaces pb ON pb.id = p.published_board_id \
           LEFT JOIN community.databases dbrow ON dbrow.id = p.database_id \
           LEFT JOIN community.pages dbpage ON dbpage.id = dbrow.page_id ",
    );
    push_share_rank_join(&mut qb, effective_share_viewer_id(&session.user));
    qb.push(
        " WHERE p.deleted_at IS NULL \
            AND p.assignee_id IS NOT NULL \
            AND p.assignee_id <> ",
    );
    qb.push_bind(session.user.id);
    qb.push(" AND COALESCE(p.status, 'todo') <> 'done' AND (p.author_id = ");
    qb.push_bind(session.user.id);
    qb.push(
        " OR EXISTS (SELECT 1 FROM community.page_property_events e \
                      WHERE e.page_id = p.id AND e.prop = 'assignee' AND e.by_user_id = ",
    );
    qb.push_bind(session.user.id);
    qb.push(")) AND ");
    community_search_pages_where(&mut qb, &session.user, &perms);
    qb.push(" ORDER BY p.due_date ASC NULLS LAST, p.updated_at DESC LIMIT 30");

    let rows = match qb.build_query_as::<DelegatedRow>().fetch_all(pool).await {
        Ok(r) => r,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let proj_ids: Vec<i64> = rows
        .iter()
        .filter_map(|r| r.db_row_page_id)
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    let readable_projs: HashSet<i64> = if proj_ids.is_empty() {
        HashSet::new()
    } else {
        community_page_rows_nodoc(pool, &proj_ids, &session.user)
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

    let delegated: Vec<Value> = rows
        .into_iter()
        .map(|r| {
            let proj_visible = r.db_row_page_id.is_some_and(|id| readable_projs.contains(&id));
            json!({
                "id": r.public_id,
                "public_id": r.public_id,
                "title": r.title,
                "status": r.status,
                "due": r.due_date,
                "work_item_type": r.work_item_type,
                "approval_state": r.approval_state,
                "assignee": r.assignee_username.map(|u| json!({
                    "username": u,
                    "display_name": r.assignee_display_name.unwrap_or(u),
                })),
                "project": if proj_visible {
                    r.db_row_page_public_id.map(|pid| json!({
                        "public_id": pid,
                        "title": r.db_row_title.unwrap_or_default(),
                    }))
                } else {
                    None
                },
            })
        })
        .collect();

    let unread_inbox: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM community.notifications \
          WHERE user_id = $1 AND read_at IS NULL AND archived_at IS NULL AND retracted_at IS NULL",
    )
    .bind(session.user.id)
    .fetch_one(pool)
    .await
    .unwrap_or(0);

    (
        StatusCode::OK,
        Json(json!({
            "delegated": delegated,
            "unread_inbox": unread_inbox,
        })),
    )
        .into_response()
}

// ─────────────────────────────────────────────────────────────────────────────
// 4. M2: 전용 수신함 (`/community/inbox` API)
// ─────────────────────────────────────────────────────────────────────────────

#[derive(Debug, Deserialize)]
pub struct InboxQuery {
    pub tab: Option<String>,
    pub cursor: Option<i64>,
    pub limit: Option<i64>,
}

/// `GET /community/api/inbox` — 전용 수신함 4탭(`activity`|`bookmarks`|`mentions`|`archive`).
pub async fn inbox_list(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Query(query): Query<InboxQuery>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.read",
        "GET /api/inbox",
        false,
        false,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let tab = query.tab.as_deref().unwrap_or("activity").trim();
    if !matches!(tab, "activity" | "bookmarks" | "mentions" | "archive") {
        return bad_req("수신함 탭 값이 올바르지 않습니다");
    }
    let limit = query.limit.unwrap_or(40).clamp(1, 100);
    let cursor = query.cursor.filter(|v| *v > 0);
    let pool = state.db.pool();

    #[derive(FromRow)]
    struct InboxRow {
        id: i64,
        kind: String,
        created_at: DateTime<Utc>,
        read_at: Option<DateTime<Utc>>,
        bookmarked_at: Option<DateTime<Utc>>,
        archived_at: Option<DateTime<Utc>>,
        page_id: Option<i64>,
        page_public_id: Option<Uuid>,
        page_title: Option<String>,
        page_status: Option<String>,
        page_due: Option<NaiveDate>,
        page_work_item_type: Option<String>,
        comment_id: Option<Uuid>,
        comment_body: Option<String>,
        actor_username: Option<String>,
        actor_display_name: Option<String>,
    }

    let mut qb: QueryBuilder<'_, Postgres> = QueryBuilder::new(
        "SELECT n.id, n.kind, n.created_at, n.read_at, n.bookmarked_at, n.archived_at, \
                p.id AS page_id, p.public_id AS page_public_id, p.title AS page_title, \
                p.status AS page_status, p.due_date AS page_due, p.work_item_type AS page_work_item_type, \
                c.public_id AS comment_id, c.body AS comment_body, \
                actor.username AS actor_username, actor.display_name AS actor_display_name \
           FROM community.notifications n \
           LEFT JOIN community.pages p ON p.id = n.page_id AND p.deleted_at IS NULL \
           LEFT JOIN community.comments c ON c.id = n.comment_id AND c.deleted_at IS NULL \
           LEFT JOIN public.users actor ON actor.id = n.actor_id \
          WHERE n.user_id = ",
    );
    qb.push_bind(session.user.id);
    qb.push(" AND n.retracted_at IS NULL");
    match tab {
        "activity" => {
            qb.push(" AND n.archived_at IS NULL");
        }
        "bookmarks" => {
            qb.push(" AND n.bookmarked_at IS NOT NULL AND n.archived_at IS NULL");
        }
        "mentions" => {
            qb.push(" AND n.kind = 'mention' AND n.archived_at IS NULL");
        }
        "archive" => {
            qb.push(" AND n.archived_at IS NOT NULL");
        }
        _ => {}
    }
    if let Some(cid) = cursor {
        qb.push(" AND n.id < ");
        qb.push_bind(cid);
    }
    qb.push(" ORDER BY n.id DESC LIMIT ");
    qb.push_bind(limit + 1);

    let mut rows = match qb.build_query_as::<InboxRow>().fetch_all(pool).await {
        Ok(r) => r,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let has_more = rows.len() > limit as usize;
    if has_more {
        rows.truncate(limit as usize);
    }
    let next_cursor = if has_more { rows.last().map(|r| r.id) } else { None };

    let page_ids: Vec<i64> = rows
        .iter()
        .filter_map(|r| r.page_id)
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    let readable_ids: HashSet<i64> = if page_ids.is_empty() {
        HashSet::new()
    } else {
        community_page_rows_nodoc(pool, &page_ids, &session.user)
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

    let items: Vec<Value> = rows
        .into_iter()
        .map(|r| {
            let page_readable = r.page_id.is_some_and(|id| readable_ids.contains(&id));
            let excerpt: Option<String> = r.comment_body.as_ref().map(|b| b.chars().take(120).collect());
            json!({
                "id": r.id,
                "kind": r.kind,
                "created_at": r.created_at,
                "read_at": r.read_at,
                "bookmarked_at": r.bookmarked_at,
                "archived_at": r.archived_at,
                "actor": r.actor_username.map(|u| json!({
                    "username": u,
                    "display_name": r.actor_display_name.unwrap_or(u),
                })),
                "page": if page_readable {
                    r.page_public_id.map(|pid| json!({
                        "public_id": pid,
                        "title": r.page_title.unwrap_or_default(),
                        "status": r.page_status,
                        "due": r.page_due,
                        "work_item_type": r.page_work_item_type,
                    }))
                } else {
                    None
                },
                "comment_id": if page_readable { r.comment_id } else { None },
                "comment_excerpt": if page_readable { excerpt } else { None },
            })
        })
        .collect();

    let unread_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM community.notifications \
          WHERE user_id = $1 AND read_at IS NULL AND archived_at IS NULL AND retracted_at IS NULL",
    )
    .bind(session.user.id)
    .fetch_one(pool)
    .await
    .unwrap_or(0);

    (
        StatusCode::OK,
        Json(json!({
            "tab": tab,
            "items": items,
            "next_cursor": next_cursor,
            "unread_count": unread_count,
        })),
    )
        .into_response()
}

#[derive(Debug, Deserialize)]
pub struct NotificationPatchBody {
    pub read: Option<bool>,
    pub bookmark: Option<bool>,
    pub archive: Option<bool>,
}

/// `PATCH /community/api/notifications/{id}` — 수신함 알림 읽음/북마크/보관 토글.
pub async fn notification_patch(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(nid): AxumPath<i64>,
    Json(body): Json<NotificationPatchBody>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.write",
        "PATCH /api/notifications/{id}",
        false,
        true,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };
    if nid <= 0 {
        return json_err(StatusCode::NOT_FOUND, "알림을 찾을 수 없습니다");
    }
    let pool = state.db.pool();

    #[derive(FromRow)]
    struct NotifRow {
        id: i64,
        read_at: Option<DateTime<Utc>>,
        bookmarked_at: Option<DateTime<Utc>>,
        archived_at: Option<DateTime<Utc>>,
    }
    let updated = sqlx::query_as::<_, NotifRow>(
        "UPDATE community.notifications \
            SET read_at = CASE WHEN $3::bool IS TRUE THEN COALESCE(read_at, now()) \
                               WHEN $3::bool IS FALSE THEN NULL ELSE read_at END, \
                bookmarked_at = CASE WHEN $4::bool IS TRUE THEN COALESCE(bookmarked_at, now()) \
                                     WHEN $4::bool IS FALSE THEN NULL ELSE bookmarked_at END, \
                archived_at = CASE WHEN $5::bool IS TRUE THEN COALESCE(archived_at, now()) \
                                   WHEN $5::bool IS FALSE THEN NULL ELSE archived_at END \
          WHERE id = $1 AND user_id = $2 AND retracted_at IS NULL \
         RETURNING id, read_at, bookmarked_at, archived_at",
    )
    .bind(nid)
    .bind(session.user.id)
    .bind(body.read)
    .bind(body.bookmark)
    .bind(body.archive)
    .fetch_optional(pool)
    .await;

    match updated {
        Ok(Some(r)) => (
            StatusCode::OK,
            Json(json!({
                "notification": {
                    "id": r.id,
                    "read_at": r.read_at,
                    "bookmarked_at": r.bookmarked_at,
                    "archived_at": r.archived_at,
                }
            })),
        )
            .into_response(),
        Ok(None) => json_err(StatusCode::NOT_FOUND, "알림을 찾을 수 없습니다"),
        Err(_) => json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    }
}

/// `POST /community/api/inbox/archive-read` — 이미 읽은 비북마크 알림 일괄 보관.
pub async fn inbox_archive_read(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.write",
        "POST /api/inbox/archive-read",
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
    let res = sqlx::query(
        "UPDATE community.notifications \
            SET archived_at = now() \
          WHERE user_id = $1 AND read_at IS NOT NULL AND archived_at IS NULL \
            AND bookmarked_at IS NULL AND retracted_at IS NULL",
    )
    .bind(session.user.id)
    .execute(pool)
    .await;

    match res {
        Ok(r) => (StatusCode::OK, Json(json!({ "archived": r.rows_affected() }))).into_response(),
        Err(_) => json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// 5. M2: 내 작업 개인 섹션 & 배치 (`user_task_sections`, `user_task_placements`)
// ─────────────────────────────────────────────────────────────────────────────

#[derive(FromRow)]
pub struct UserTaskSectionRow {
    pub id: i64,
    pub public_id: Uuid,
    pub name: String,
    pub position: i32,
    pub is_default: bool,
    pub default_key: Option<String>,
}

/// 첫 진입 시 기본 개인 섹션 4종을 멱등 시드하고 사용자의 개인 섹션 목록을 돌려준다.
pub async fn ensure_and_load_user_sections(
    pool: &sqlx::PgPool,
    user_id: i64,
) -> Result<Vec<UserTaskSectionRow>, sqlx::Error> {
    let existing = sqlx::query_as::<_, UserTaskSectionRow>(
        "SELECT id, public_id, name, position, is_default, default_key \
           FROM community.user_task_sections \
          WHERE user_id = $1 \
          ORDER BY position ASC, id ASC",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await?;

    if !existing.is_empty() {
        return Ok(existing);
    }

    for (idx, (key, label)) in DEFAULT_MY_TASK_SECTIONS.iter().enumerate() {
        let _ = sqlx::query(
            "INSERT INTO community.user_task_sections \
             (user_id, name, position, is_default, default_key) \
             VALUES ($1, $2, $3, true, $4) \
             ON CONFLICT (user_id, lower(name)) DO NOTHING",
        )
        .bind(user_id)
        .bind(*label)
        .bind(((idx + 1) * 100) as i32)
        .bind(*key)
        .execute(pool)
        .await;
    }

    sqlx::query_as::<_, UserTaskSectionRow>(
        "SELECT id, public_id, name, position, is_default, default_key \
           FROM community.user_task_sections \
          WHERE user_id = $1 \
          ORDER BY position ASC, id ASC",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}

fn section_json(s: &UserTaskSectionRow) -> Value {
    json!({
        "id": s.public_id,
        "name": s.name,
        "position": s.position,
        "is_default": s.is_default,
        "default_key": s.default_key,
    })
}

/// `GET /community/api/my-tasks/sections` — 내 작업 개인 섹션 목록.
pub async fn my_tasks_sections_list(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.read",
        "GET /api/my-tasks/sections",
        false,
        false,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };
    let rows = match ensure_and_load_user_sections(state.db.pool(), session.user.id).await {
        Ok(r) => r,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };
    let sections: Vec<Value> = rows.iter().map(section_json).collect();
    (StatusCode::OK, Json(json!({ "sections": sections }))).into_response()
}

#[derive(Debug, Deserialize)]
pub struct CreateSectionBody {
    pub name: String,
    pub position: Option<i32>,
}

/// `POST /community/api/my-tasks/sections` — 내 작업 개인 섹션 추가.
pub async fn my_tasks_sections_create(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Json(body): Json<CreateSectionBody>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.write",
        "POST /api/my-tasks/sections",
        false,
        true,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };
    let Some(name) = clean_opt_text(Some(&Value::String(body.name)), 60, false) else {
        return bad_req("섹션 이름은 1~60자로 입력하세요");
    };
    let pool = state.db.pool();
    let cur = match ensure_and_load_user_sections(pool, session.user.id).await {
        Ok(r) => r,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };
    if cur.len() as i64 >= MAX_MY_TASK_SECTIONS {
        return bad_req("개인 섹션은 최대 50개까지 둘 수 있습니다");
    }
    let next_pos = body
        .position
        .unwrap_or_else(|| cur.iter().map(|s| s.position).max().unwrap_or(0) + 100);

    let created = sqlx::query_as::<_, UserTaskSectionRow>(
        "INSERT INTO community.user_task_sections (user_id, name, position, is_default) \
         VALUES ($1, $2, $3, false) \
         RETURNING id, public_id, name, position, is_default, default_key",
    )
    .bind(session.user.id)
    .bind(&name)
    .bind(next_pos)
    .fetch_one(pool)
    .await;

    match created {
        Ok(r) => (StatusCode::CREATED, Json(json!({ "section": section_json(&r) }))).into_response(),
        Err(e) if e.as_database_error().is_some_and(|db| db.code().as_deref() == Some("23505")) => {
            json_err(StatusCode::CONFLICT, "같은 이름의 개인 섹션이 이미 있습니다")
        }
        Err(_) => json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    }
}

#[derive(Debug, Deserialize)]
pub struct PatchSectionBody {
    pub name: Option<String>,
    pub position: Option<i32>,
}

/// `PATCH /community/api/my-tasks/sections/{id}` — 개인 섹션 이름·순서 변경.
pub async fn my_tasks_section_patch(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(id_str): AxumPath<String>,
    Json(body): Json<PatchSectionBody>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.write",
        "PATCH /api/my-tasks/sections/{id}",
        false,
        true,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };
    let Some(sec_uuid) = parse_uuid_str(&id_str) else {
        return json_err(StatusCode::NOT_FOUND, "섹션을 찾을 수 없습니다");
    };
    let next_name = match body.name {
        None => None,
        Some(raw) => match clean_opt_text(Some(&Value::String(raw)), 60, false) {
            Some(n) => Some(n),
            None => return bad_req("섹션 이름은 1~60자로 입력하세요"),
        },
    };
    let pool = state.db.pool();
    let updated = sqlx::query_as::<_, UserTaskSectionRow>(
        "UPDATE community.user_task_sections \
            SET name = COALESCE($3, name), \
                position = COALESCE($4, position) \
          WHERE public_id = $1 AND user_id = $2 \
         RETURNING id, public_id, name, position, is_default, default_key",
    )
    .bind(sec_uuid)
    .bind(session.user.id)
    .bind(next_name)
    .bind(body.position)
    .fetch_optional(pool)
    .await;

    match updated {
        Ok(Some(r)) => (StatusCode::OK, Json(json!({ "section": section_json(&r) }))).into_response(),
        Ok(None) => json_err(StatusCode::NOT_FOUND, "섹션을 찾을 수 없습니다"),
        Err(e) if e.as_database_error().is_some_and(|db| db.code().as_deref() == Some("23505")) => {
            json_err(StatusCode::CONFLICT, "같은 이름의 개인 섹션이 이미 있습니다")
        }
        Err(_) => json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    }
}

/// `DELETE /community/api/my-tasks/sections/{id}` — 사용자 정의 개인 섹션 삭제.
pub async fn my_tasks_section_delete(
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
        "DELETE /api/my-tasks/sections/{id}",
        false,
        true,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };
    let Some(sec_uuid) = parse_uuid_str(&id_str) else {
        return json_err(StatusCode::NOT_FOUND, "섹션을 찾을 수 없습니다");
    };
    let pool = state.db.pool();
    let del = sqlx::query_scalar::<_, i64>(
        "DELETE FROM community.user_task_sections \
          WHERE public_id = $1 AND user_id = $2 AND is_default = false \
         RETURNING id",
    )
    .bind(sec_uuid)
    .bind(session.user.id)
    .fetch_optional(pool)
    .await;

    match del {
        Ok(Some(_)) => (StatusCode::OK, Json(json!({ "deleted": true }))).into_response(),
        Ok(None) => bad_req("기본 섹션은 지울 수 없거나 섹션이 없습니다"),
        Err(_) => json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    }
}

#[derive(Debug, Deserialize)]
pub struct PlacementPatchBody {
    pub task_id: String,
    pub section_id: String,
    pub position: Option<i32>,
}

/// `PATCH /community/api/my-tasks/placements` — 내 작업 보드/목록 개인 섹션 이동(원본 프로젝트 섹션 불변).
pub async fn my_tasks_placement_patch(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Json(body): Json<PlacementPatchBody>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.write",
        "PATCH /api/my-tasks/placements",
        false,
        true,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };
    let Some(task_uuid) = parse_uuid_str(body.task_id.trim()) else {
        return bad_req("task_id 형식이 올바르지 않습니다");
    };
    let Some(sec_uuid) = parse_uuid_str(body.section_id.trim()) else {
        return bad_req("section_id 형식이 올바르지 않습니다");
    };
    let pool = state.db.pool();
    let page = match community_page_row_nodoc(pool, task_uuid, &session.user).await {
        Ok(Some(r)) => r,
        Ok(None) => return json_err(StatusCode::NOT_FOUND, "작업을 찾을 수 없습니다"),
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };
    let (can_read, reason) = community_authz::decide_page_read(&session.user, &page);
    if !can_read || reason == "admin_all" || reason == "board_moderator" {
        return json_err(StatusCode::NOT_FOUND, "작업을 찾을 수 없습니다");
    }

    let sec_id: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM community.user_task_sections WHERE public_id = $1 AND user_id = $2",
    )
    .bind(sec_uuid)
    .bind(session.user.id)
    .fetch_optional(pool)
    .await
    .ok()
    .flatten();
    let Some(section_db_id) = sec_id else {
        return json_err(StatusCode::NOT_FOUND, "개인 섹션을 찾을 수 없습니다");
    };

    let pos = body.position.unwrap_or(0);
    if sqlx::query(
        "INSERT INTO community.user_task_placements (user_id, page_id, section_id, position, updated_at) \
         VALUES ($1, $2, $3, $4, now()) \
         ON CONFLICT (user_id, page_id) DO UPDATE \
            SET section_id = EXCLUDED.section_id, \
                position = EXCLUDED.position, \
                updated_at = now()",
    )
    .bind(session.user.id)
    .bind(page.id)
    .bind(section_db_id)
    .bind(pos)
    .execute(pool)
    .await
    .is_err()
    {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    (
        StatusCode::OK,
        Json(json!({
            "placement": {
                "task_id": page.public_id,
                "section_id": sec_uuid,
                "position": pos,
            }
        })),
    )
        .into_response()
}

// ─────────────────────────────────────────────────────────────────────────────
// 6. M2: 마지막 방문 탭(`user_view_prefs`), 프로젝트 메시지/지식 탭
// ─────────────────────────────────────────────────────────────────────────────

#[derive(Debug, Deserialize)]
pub struct ViewPrefsQuery {
    pub database_id: String,
}

#[derive(Debug, Deserialize)]
pub struct ViewPrefsPutBody {
    pub database_id: String,
    pub last_view_id: String,
}

/// `GET /community/api/me/view-prefs?database_id=<uuid>` — 사용자별 마지막 방문 탭 조회.
pub async fn view_prefs_get(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Query(query): Query<ViewPrefsQuery>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.read",
        "GET /api/me/view-prefs",
        false,
        false,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };
    let Some(db_uuid) = parse_uuid_str(query.database_id.trim()) else {
        return bad_req("database_id 형식이 올바르지 않습니다");
    };
    let pool = state.db.pool();
    let Ok(Some(db_row)) = community_db_row(pool, db_uuid).await else {
        return json_err(StatusCode::NOT_FOUND, "프로젝트를 찾을 수 없습니다");
    };
    let Ok(Some(proj_page)) = community_page_row_by_id(pool, db_row.page_id, &session.user, false, false, false).await else {
        return json_err(StatusCode::NOT_FOUND, "프로젝트를 찾을 수 없습니다");
    };
    if !community_authz::decide_page_read(&session.user, &proj_page).0 {
        return json_err(StatusCode::NOT_FOUND, "프로젝트를 찾을 수 없습니다");
    }
    let last_view_id: Option<String> = sqlx::query_scalar(
        "SELECT last_view_id FROM community.user_view_prefs WHERE user_id = $1 AND database_id = $2",
    )
    .bind(session.user.id)
    .bind(db_row.id)
    .fetch_optional(pool)
    .await
    .ok()
    .flatten();

    (StatusCode::OK, Json(json!({ "last_view_id": last_view_id }))).into_response()
}

/// `PUT /community/api/me/view-prefs` — 마지막 방문 프로젝트 탭 저장.
pub async fn view_prefs_put(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Json(body): Json<ViewPrefsPutBody>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.read",
        "PUT /api/me/view-prefs",
        false,
        true,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };
    let Some(db_uuid) = parse_uuid_str(body.database_id.trim()) else {
        return bad_req("database_id 형식이 올바르지 않습니다");
    };
    let view_id = body.last_view_id.trim();
    if view_id.is_empty() || view_id.chars().count() > 64 {
        return bad_req("last_view_id 길이가 올바르지 않습니다");
    }
    let pool = state.db.pool();
    let Ok(Some(db_row)) = community_db_row(pool, db_uuid).await else {
        return json_err(StatusCode::NOT_FOUND, "프로젝트를 찾을 수 없습니다");
    };
    let Ok(Some(proj_page)) = community_page_row_by_id(pool, db_row.page_id, &session.user, false, false, false).await else {
        return json_err(StatusCode::NOT_FOUND, "프로젝트를 찾을 수 없습니다");
    };
    if !community_authz::decide_page_read(&session.user, &proj_page).0 {
        return json_err(StatusCode::NOT_FOUND, "프로젝트를 찾을 수 없습니다");
    }
    if sqlx::query(
        "INSERT INTO community.user_view_prefs (user_id, database_id, last_view_id, updated_at) \
         VALUES ($1, $2, $3, now()) \
         ON CONFLICT (user_id, database_id) DO UPDATE \
            SET last_view_id = EXCLUDED.last_view_id, updated_at = now()",
    )
    .bind(session.user.id)
    .bind(db_row.id)
    .bind(view_id)
    .execute(pool)
    .await
    .is_err()
    {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }
    (StatusCode::OK, Json(json!({ "last_view_id": view_id }))).into_response()
}

/// 프로젝트 ID(`pages.public_id` 또는 `databases.public_id`) 로 프로젝트 페이지와 DB 행을 연다.
pub(crate) async fn resolve_project_for_viewer(
    pool: &sqlx::PgPool,
    id_str: &str,
    viewer: &UserRow,
) -> Result<(PageRow, crate::db_props::DbRow), Response> {
    let Some(uid) = parse_uuid_str(id_str) else {
        return Err(json_err(StatusCode::NOT_FOUND, "프로젝트를 찾을 수 없습니다"));
    };
    let page = match community_page_row_nodoc(pool, uid, viewer).await {
        Ok(Some(r)) => r,
        Ok(None) => {
            let Ok(Some(db)) = community_db_row(pool, uid).await else {
                return Err(json_err(StatusCode::NOT_FOUND, "프로젝트를 찾을 수 없습니다"));
            };
            let Ok(Some(r)) = community_page_row_by_id(pool, db.page_id, viewer, false, false, false).await else {
                return Err(json_err(StatusCode::NOT_FOUND, "프로젝트를 찾을 수 없습니다"));
            };
            r
        }
        Err(_) => return Err(json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류")),
    };
    let (can_read, code) = community_authz::decide_page_read(viewer, &page);
    if !can_read || code == "admin_all" || code == "board_moderator" {
        return Err(json_err(StatusCode::NOT_FOUND, "프로젝트를 찾을 수 없습니다"));
    }
    let Some(db_uuid) = page.db_self_public_id else {
        return Err(bad_req("데이터베이스/프로젝트 페이지가 아닙니다"));
    };
    let Ok(Some(db_row)) = community_db_row(pool, db_uuid).await else {
        return Err(json_err(StatusCode::NOT_FOUND, "프로젝트를 찾을 수 없습니다"));
    };
    Ok((page, db_row))
}

/// `GET /community/api/projects/{id}/messages` — 프로젝트 메시지 목록.
pub async fn project_messages_list(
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
        "GET /api/projects/{id}/messages",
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
    let (proj_page, db_row) = match resolve_project_for_viewer(pool, &id_str, &session.user).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let can_post = community_authz::decide_page_change(&session.user, &proj_page).0;

    #[derive(FromRow)]
    struct MsgRow {
        public_id: Uuid,
        title: String,
        body: String,
        pinned: bool,
        author_id: i64,
        author_username: String,
        author_display_name: Option<String>,
        created_at: DateTime<Utc>,
    }
    let rows = sqlx::query_as::<_, MsgRow>(
        "SELECT m.public_id, m.title, m.body, m.pinned, m.author_id, \
                u.username AS author_username, u.display_name AS author_display_name, m.created_at \
           FROM community.project_messages m \
           JOIN public.users u ON u.id = m.author_id \
          WHERE m.database_id = $1 AND m.deleted_at IS NULL \
          ORDER BY m.pinned DESC, m.created_at DESC, m.id DESC \
          LIMIT 100",
    )
    .bind(db_row.id)
    .fetch_all(pool)
    .await
    .unwrap_or_default();

    let can_manage = community_authz::decide_page_manage(&session.user, &proj_page).0;
    let messages: Vec<Value> = rows
        .into_iter()
        .map(|r| {
            let can_delete = can_manage || r.author_id == session.user.id;
            json!({
                "id": r.public_id,
                "title": r.title,
                "body": r.body,
                "pinned": r.pinned,
                "author": {
                    "username": r.author_username,
                    "display_name": r.author_display_name.unwrap_or_else(|| r.author_username.clone()),
                },
                "can_delete": can_delete,
                "created_at": r.created_at,
            })
        })
        .collect();

    (
        StatusCode::OK,
        Json(json!({ "messages": messages, "can_post": can_post })),
    )
        .into_response()
}

#[derive(Debug, Deserialize)]
pub struct CreateProjectMessageBody {
    pub title: String,
    pub body: String,
    pub pinned: Option<bool>,
}

/// `POST /community/api/projects/{id}/messages` — 프로젝트 메시지 작성.
pub async fn project_messages_create(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(id_str): AxumPath<String>,
    Json(body): Json<CreateProjectMessageBody>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.write",
        "POST /api/projects/{id}/messages",
        false,
        true,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };
    let Some(title) = clean_opt_text(Some(&Value::String(body.title)), 120, false) else {
        return bad_req("제목은 1~120자로 입력하세요");
    };
    let msg_body = body.body.trim().to_string();
    if msg_body.is_empty() || msg_body.chars().count() > 10000 {
        return bad_req("본문은 1~10000자로 입력하세요");
    }

    let pool = state.db.pool();
    let (proj_page, db_row) = match resolve_project_for_viewer(pool, &id_str, &session.user).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let (can_edit, reason) = community_authz::decide_page_change(&session.user, &proj_page);
    if !can_edit {
        return json_err(StatusCode::FORBIDDEN, reason);
    }

    #[derive(FromRow)]
    struct CreatedMsg {
        public_id: Uuid,
        created_at: DateTime<Utc>,
    }
    let created = match sqlx::query_as::<_, CreatedMsg>(
        "INSERT INTO community.project_messages (database_id, title, body, pinned, author_id) \
         VALUES ($1, $2, $3, $4, $5) \
         RETURNING public_id, created_at",
    )
    .bind(db_row.id)
    .bind(&title)
    .bind(&msg_body)
    .bind(body.pinned.unwrap_or(false))
    .bind(session.user.id)
    .fetch_one(pool)
    .await
    {
        Ok(r) => r,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    // 프로젝트 작업 담당자·협업자에게 project_message 알림(작성자 제외, 읽을 수 있는 사람만)
    let member_ids: Vec<i64> = sqlx::query_scalar(
        "SELECT DISTINCT uid FROM ( \
             SELECT p.assignee_id AS uid FROM community.pages p \
              WHERE p.deleted_at IS NULL AND p.assignee_id IS NOT NULL \
                AND (p.database_id = $1 OR EXISTS (SELECT 1 FROM community.task_project_placements tp WHERE tp.database_id = $1 AND tp.page_id = p.id)) \
             UNION \
             SELECT ps.user_id AS uid FROM community.page_shares ps WHERE ps.page_id = $2 AND ps.user_id IS NOT NULL \
         ) t WHERE uid <> $3",
    )
    .bind(db_row.id)
    .bind(proj_page.id)
    .bind(session.user.id)
    .fetch_all(pool)
    .await
    .unwrap_or_default();

    for uid in member_ids {
        let _ = community_notify(
            pool,
            uid,
            "project_message",
            Some(session.user.id),
            Some(proj_page.id),
            None,
            None,
            None,
        )
        .await;
    }

    (
        StatusCode::CREATED,
        Json(json!({
            "message": {
                "id": created.public_id,
                "title": title,
                "body": msg_body,
                "pinned": body.pinned.unwrap_or(false),
                "author": {
                    "username": session.user.username,
                    "display_name": session.user.display_name.as_deref().unwrap_or(&session.user.username),
                },
                "can_delete": true,
                "created_at": created.created_at,
            }
        })),
    )
        .into_response()
}

/// `DELETE /community/api/project-messages/{mid}` — 프로젝트 메시지 논리 삭제(`deleted_at` 갱신).
pub async fn project_message_delete(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(mid_str): AxumPath<String>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.write",
        "DELETE /api/project-messages/{mid}",
        false,
        true,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };
    let Some(mid) = parse_uuid_str(&mid_str) else {
        return json_err(StatusCode::NOT_FOUND, "메시지를 찾을 수 없습니다");
    };
    let pool = state.db.pool();

    #[derive(FromRow)]
    struct MsgTarget {
        id: i64,
        author_id: i64,
        proj_page_id: i64,
    }
    let Some(row) = sqlx::query_as::<_, MsgTarget>(
        "SELECT m.id, m.author_id, d.page_id AS proj_page_id \
           FROM community.project_messages m \
           JOIN community.databases d ON d.id = m.database_id \
          WHERE m.public_id = $1 AND m.deleted_at IS NULL",
    )
    .bind(mid)
    .fetch_optional(pool)
    .await
    .ok()
    .flatten() else {
        return json_err(StatusCode::NOT_FOUND, "메시지를 찾을 수 없습니다");
    };

    let Ok(Some(proj_page)) = community_page_row_by_id(pool, row.proj_page_id, &session.user, false, false, false).await else {
        return json_err(StatusCode::NOT_FOUND, "메시지를 찾을 수 없습니다");
    };
    let can_manage = community_authz::decide_page_manage(&session.user, &proj_page).0;
    if !can_manage && row.author_id != session.user.id {
        return json_err(StatusCode::FORBIDDEN, "삭제 권한이 없습니다");
    }

    if sqlx::query(
        "UPDATE community.project_messages SET deleted_at = now(), deleted_by = $2 WHERE id = $1 AND deleted_at IS NULL",
    )
    .bind(row.id)
    .bind(session.user.id)
    .execute(pool)
    .await
    .is_err()
    {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    (StatusCode::OK, Json(json!({ "deleted": true }))).into_response()
}

/// `GET /community/api/projects/{id}/knowledge` — 프로젝트 하위 문서·화이트보드·작업 첨부 파일 통합 지식 목록.
pub async fn project_knowledge(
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
        "GET /api/projects/{id}/knowledge",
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
    let (proj_page, db_row) = match resolve_project_for_viewer(pool, &id_str, &session.user).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let perms = load_user_permissions(pool, &session.user.role)
        .await
        .unwrap_or_default();

    #[derive(FromRow)]
    struct DocItem {
        public_id: Uuid,
        title: String,
        icon: Option<String>,
        page_kind: String,
        updated_at: DateTime<Utc>,
    }
    let mut qb_docs: QueryBuilder<'_, Postgres> = QueryBuilder::new(
        "SELECT p.public_id, p.title, p.icon, p.page_kind, p.updated_at \
           FROM community.pages p \
           JOIN community.spaces s ON s.id = p.space_id \
           LEFT JOIN public.users owner ON owner.id = s.owner_user_id \
           LEFT JOIN community.spaces pb ON pb.id = p.published_board_id ",
    );
    push_share_rank_join(&mut qb_docs, effective_share_viewer_id(&session.user));
    qb_docs.push(" WHERE p.deleted_at IS NULL AND p.parent_page_id = ");
    qb_docs.push_bind(proj_page.id);
    qb_docs.push(" AND ");
    community_search_pages_where(&mut qb_docs, &session.user, &perms);
    qb_docs.push(" ORDER BY p.updated_at DESC LIMIT 100");
    let doc_rows = qb_docs
        .build_query_as::<DocItem>()
        .fetch_all(pool)
        .await
        .unwrap_or_default();

    #[derive(FromRow)]
    struct AttItem {
        att_public_id: Uuid,
        filename: String,
        mime: String,
        bytes: i64,
        task_public_id: Uuid,
        task_title: String,
        created_at: DateTime<Utc>,
    }
    let mut qb_att: QueryBuilder<'_, Postgres> = QueryBuilder::new(
        "SELECT a.public_id AS att_public_id, a.original_name AS filename, a.mime, \
                a.size_bytes AS bytes, p.public_id AS task_public_id, p.title AS task_title, a.created_at \
           FROM community.page_attachments a \
           JOIN community.pages p ON p.id = a.page_id \
           JOIN community.spaces s ON s.id = p.space_id \
           LEFT JOIN public.users owner ON owner.id = s.owner_user_id \
           LEFT JOIN community.spaces pb ON pb.id = p.published_board_id ",
    );
    push_share_rank_join(&mut qb_att, effective_share_viewer_id(&session.user));
    qb_att.push(
        " WHERE a.deleted_at IS NULL AND a.purged_at IS NULL AND p.deleted_at IS NULL \
            AND (p.id = ",
    );
    qb_att.push_bind(proj_page.id);
    qb_att.push(" OR p.database_id = ");
    qb_att.push_bind(db_row.id);
    qb_att.push(" OR EXISTS (SELECT 1 FROM community.task_project_placements tp WHERE tp.database_id = ");
    qb_att.push_bind(db_row.id);
    qb_att.push(" AND tp.page_id = p.id)) AND ");
    community_search_pages_where(&mut qb_att, &session.user, &perms);
    qb_att.push(" ORDER BY a.created_at DESC LIMIT 100");
    let att_rows = qb_att
        .build_query_as::<AttItem>()
        .fetch_all(pool)
        .await
        .unwrap_or_default();

    #[derive(FromRow)]
    struct WbItem {
        public_id: Uuid,
        title: String,
        kind: String,
        version_no: i32,
        task_public_id: Uuid,
        task_title: String,
        updated_at: DateTime<Utc>,
    }
    let mut qb_wb: QueryBuilder<'_, Postgres> = QueryBuilder::new(
        "SELECT w.public_id, p.title, w.kind, w.version_no, \
                p.public_id AS task_public_id, p.title AS task_title, p.updated_at \
           FROM community.whiteboards w \
           JOIN community.pages p ON p.id = w.page_id \
           JOIN community.spaces s ON s.id = p.space_id \
           LEFT JOIN public.users owner ON owner.id = s.owner_user_id \
           LEFT JOIN community.spaces pb ON pb.id = p.published_board_id ",
    );
    push_share_rank_join(&mut qb_wb, effective_share_viewer_id(&session.user));
    qb_wb.push(
        " WHERE p.deleted_at IS NULL \
            AND NOT EXISTS (SELECT 1 FROM community.whiteboards newer WHERE newer.page_id = w.page_id AND newer.version_no > w.version_no) \
            AND (p.id = ",
    );
    qb_wb.push_bind(proj_page.id);
    qb_wb.push(" OR p.database_id = ");
    qb_wb.push_bind(db_row.id);
    qb_wb.push(" OR EXISTS (SELECT 1 FROM community.task_project_placements tp WHERE tp.database_id = ");
    qb_wb.push_bind(db_row.id);
    qb_wb.push(" AND tp.page_id = p.id)) AND ");
    community_search_pages_where(&mut qb_wb, &session.user, &perms);
    qb_wb.push(" ORDER BY p.updated_at DESC LIMIT 50");
    let wb_rows = qb_wb
        .build_query_as::<WbItem>()
        .fetch_all(pool)
        .await
        .unwrap_or_default();

    (
        StatusCode::OK,
        Json(json!({
            "documents": doc_rows.into_iter().map(|d| json!({
                "id": d.public_id,
                "title": d.title,
                "icon": d.icon,
                "page_kind": d.page_kind,
                "updated_at": d.updated_at,
            })).collect::<Vec<_>>(),
            "attachments": att_rows.into_iter().map(|a| json!({
                "id": a.att_public_id,
                "filename": a.filename,
                "mime": a.mime,
                "bytes": a.bytes,
                "task_id": a.task_public_id,
                "task_title": a.task_title,
                "created_at": a.created_at,
            })).collect::<Vec<_>>(),
            "whiteboards": wb_rows.into_iter().map(|w| json!({
                "id": w.public_id,
                "title": w.title,
                "kind": w.kind,
                "version_no": w.version_no,
                "task_id": w.task_public_id,
                "task_title": w.task_title,
                "updated_at": w.updated_at,
            })).collect::<Vec<_>>(),
        })),
    )
        .into_response()
}

// ─────────────────────────────────────────────────────────────────────────────
// 7. M3: 멀티홈 (`task_project_placements`), 종속 관계, 간트 기준선, 일괄 실행, 복제
// ─────────────────────────────────────────────────────────────────────────────

#[derive(Debug, Deserialize)]
pub struct MultiHomeAddBody {
    pub project_id: Option<String>,
    pub database_id: Option<String>,
    pub section: Option<String>,
    pub position: Option<i32>,
}

/// `POST /community/api/pages/{id}/projects` — 작업을 추가 프로젝트에 배치(멀티홈).
pub async fn page_projects_add(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(id_str): AxumPath<String>,
    Json(body): Json<MultiHomeAddBody>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.write",
        "POST /api/pages/{id}/projects",
        false,
        true,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };
    let Some(task_uuid) = parse_uuid_str(&id_str) else {
        return json_err(StatusCode::NOT_FOUND, "작업을 찾을 수 없습니다");
    };
    let Some(target_str) = body.database_id.as_deref().or(body.project_id.as_deref()) else {
        return bad_req("project_id 또는 database_id 가 필요합니다");
    };
    let pool = state.db.pool();
    let page = match community_page_row_nodoc(pool, task_uuid, &session.user).await {
        Ok(Some(r)) => r,
        Ok(None) => return json_err(StatusCode::NOT_FOUND, "작업을 찾을 수 없습니다"),
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };
    let (can_edit, reason) = community_authz::decide_page_change(&session.user, &page);
    if !can_edit {
        return json_err(StatusCode::FORBIDDEN, reason);
    }

    let (proj_page, db_row) = match resolve_project_for_viewer(pool, target_str.trim(), &session.user).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    if !community_authz::decide_page_change(&session.user, &proj_page).0 {
        return json_err(StatusCode::FORBIDDEN, "대상 프로젝트 편집 권한이 없습니다");
    }
    if page.database_id == Some(db_row.id) {
        return bad_req("이미 기본 소속 프로젝트입니다");
    }

    let cnt: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM community.task_project_placements WHERE page_id = $1",
    )
    .bind(page.id)
    .fetch_one(pool)
    .await
    .unwrap_or(0);
    if cnt >= MAX_PROJECTS_PER_TASK {
        return bad_req("한 작업은 추가 프로젝트 20개까지만 연결할 수 있습니다");
    }

    let sec = body
        .section
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let pos = body.position.unwrap_or(0);

    let mut tx = match pool.begin().await {
        Ok(t) => t,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };
    if sqlx::query(
        "INSERT INTO community.task_project_placements \
         (page_id, database_id, section_value, position, added_by) \
         VALUES ($1, $2, $3, $4, $5) \
         ON CONFLICT (page_id, database_id) DO UPDATE \
            SET section_value = COALESCE(EXCLUDED.section_value, community.task_project_placements.section_value), \
                position = EXCLUDED.position",
    )
    .bind(page.id)
    .bind(db_row.id)
    .bind(&sec)
    .bind(pos)
    .bind(session.user.id)
    .execute(&mut *tx)
    .await
    .is_err()
    {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    let _ = community_insert_property_event(
        &mut *tx,
        page.id,
        "multihome",
        None,
        Some(&db_row.public_id.to_string()),
        session.user.id,
    )
    .await;

    if tx.commit().await.is_err() {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    let perms = load_user_permissions(pool, &session.user.role)
        .await
        .unwrap_or_default();
    let triggered_rules = crate::project_rules_handlers::run_matching_project_rules(
        pool,
        page.public_id,
        &session.user,
        &perms,
        crate::project_rules_handlers::RuleEvent::TaskAdded {
            database_id: db_row.id,
            section: sec.as_deref(),
        },
    )
    .await;

    let projects = load_visible_task_projects_json(pool, &page, &session.user).await;
    (
        StatusCode::OK,
        Json(json!({ "projects": projects, "triggered_rules": triggered_rules })),
    )
        .into_response()
}

#[derive(Debug, Deserialize)]
pub struct MultiHomePatchBody {
    pub section: Option<String>,
    pub position: Option<i32>,
}

/// `PATCH /community/api/pages/{id}/projects/{db_id}` — 특정 프로젝트 맥락의 섹션/순서만 변경.
pub async fn page_projects_patch(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath((id_str, db_str)): AxumPath<(String, String)>,
    Json(body): Json<MultiHomePatchBody>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.write",
        "PATCH /api/pages/{id}/projects/{db_id}",
        false,
        true,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };
    let Some(task_uuid) = parse_uuid_str(&id_str) else {
        return json_err(StatusCode::NOT_FOUND, "작업을 찾을 수 없습니다");
    };
    let pool = state.db.pool();
    let page = match community_page_row_nodoc(pool, task_uuid, &session.user).await {
        Ok(Some(r)) => r,
        Ok(None) => return json_err(StatusCode::NOT_FOUND, "작업을 찾을 수 없습니다"),
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };
    let (can_edit, reason) = community_authz::decide_page_change(&session.user, &page);
    if !can_edit {
        return json_err(StatusCode::FORBIDDEN, reason);
    }
    let (_proj_page, db_row) = match resolve_project_for_viewer(pool, &db_str, &session.user).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let sec = body
        .section
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let old_sec: Option<String>;
    if page.database_id == Some(db_row.id) {
        let mut props = page
            .properties
            .as_ref()
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        old_sec = props
            .get("section")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        if let Some(ref sv) = sec {
            props.insert("section".to_string(), Value::String(sv.clone()));
        } else {
            props.remove("section");
        }
        if sqlx::query("UPDATE community.pages SET properties = $1 WHERE id = $2")
            .bind(Value::Object(props))
            .bind(page.id)
            .execute(pool)
            .await
            .is_err()
        {
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
        }
    } else {
        old_sec = sqlx::query_scalar(
            "SELECT section_value FROM community.task_project_placements WHERE page_id = $1 AND database_id = $2",
        )
        .bind(page.id)
        .bind(db_row.id)
        .fetch_optional(pool)
        .await
        .ok()
        .flatten()
        .flatten();
        if sqlx::query(
            "UPDATE community.task_project_placements \
                SET section_value = $3, \
                    position = COALESCE($4, position) \
              WHERE page_id = $1 AND database_id = $2",
        )
        .bind(page.id)
        .bind(db_row.id)
        .bind(&sec)
        .bind(body.position)
        .execute(pool)
        .await
        .is_err()
        {
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
        }
    }

    let triggered_rules = if old_sec.as_deref().unwrap_or("") != sec.as_deref().unwrap_or("") {
        let perms = load_user_permissions(pool, &session.user.role)
            .await
            .unwrap_or_default();
        crate::project_rules_handlers::run_matching_project_rules(
            pool,
            page.public_id,
            &session.user,
            &perms,
            crate::project_rules_handlers::RuleEvent::SectionChanged {
                database_id: db_row.id,
                old_section: old_sec.as_deref(),
                new_section: sec.as_deref(),
            },
        )
        .await
    } else {
        Vec::new()
    };

    let projects = load_visible_task_projects_json(pool, &page, &session.user).await;
    (
        StatusCode::OK,
        Json(json!({ "projects": projects, "triggered_rules": triggered_rules })),
    )
        .into_response()
}

/// `DELETE /community/api/pages/{id}/projects/{db_id}` — 추가 프로젝트 배치만 해제(작업 원본 유지).
pub async fn page_projects_delete(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath((id_str, db_str)): AxumPath<(String, String)>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.write",
        "DELETE /api/pages/{id}/projects/{db_id}",
        false,
        true,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };
    let Some(task_uuid) = parse_uuid_str(&id_str) else {
        return json_err(StatusCode::NOT_FOUND, "작업을 찾을 수 없습니다");
    };
    let pool = state.db.pool();
    let page = match community_page_row_nodoc(pool, task_uuid, &session.user).await {
        Ok(Some(r)) => r,
        Ok(None) => return json_err(StatusCode::NOT_FOUND, "작업을 찾을 수 없습니다"),
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };
    let (can_edit, reason) = community_authz::decide_page_change(&session.user, &page);
    if !can_edit {
        return json_err(StatusCode::FORBIDDEN, reason);
    }
    let (_proj_page, db_row) = match resolve_project_for_viewer(pool, &db_str, &session.user).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    if page.database_id == Some(db_row.id) {
        return bad_req("기본 소속 프로젝트는 멀티홈 해제로 분리할 수 없습니다");
    }

    let mut tx = match pool.begin().await {
        Ok(t) => t,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };
    if sqlx::query(
        "DELETE FROM community.task_project_placements WHERE page_id = $1 AND database_id = $2",
    )
    .bind(page.id)
    .bind(db_row.id)
    .execute(&mut *tx)
    .await
    .is_err()
    {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }
    let _ = community_insert_property_event(
        &mut *tx,
        page.id,
        "multihome",
        Some(&db_row.public_id.to_string()),
        None,
        session.user.id,
    )
    .await;
    if tx.commit().await.is_err() {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    let projects = load_visible_task_projects_json(pool, &page, &session.user).await;
    (StatusCode::OK, Json(json!({ "projects": projects }))).into_response()
}

#[derive(Debug, Deserialize)]
pub struct DependencyAddBody {
    pub predecessor_id: String,
    pub dep_type: Option<String>,
    pub lag_days: Option<i32>,
    pub auto_shift: Option<bool>,
}

/// `POST /community/api/pages/{id}/dependencies` — 선후행 종속 관계 연결(`FS`/`SS`/`FF`/`SF` + 순환 차단).
pub async fn page_dependencies_add(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(id_str): AxumPath<String>,
    Json(body): Json<DependencyAddBody>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.write",
        "POST /api/pages/{id}/dependencies",
        false,
        true,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };
    let Some(task_uuid) = parse_uuid_str(&id_str) else {
        return json_err(StatusCode::NOT_FOUND, "작업을 찾을 수 없습니다");
    };
    let Some(pred_uuid) = parse_uuid_str(body.predecessor_id.trim()) else {
        return bad_req("predecessor_id 형식이 올바르지 않습니다");
    };
    let dep_type = body.dep_type.as_deref().unwrap_or("FS").trim().to_uppercase();
    if !matches!(dep_type.as_str(), "FS" | "SS" | "FF" | "SF") {
        return bad_req("dep_type 은 FS, SS, FF, SF 중 하나여야 합니다");
    }
    let lag_days = body.lag_days.unwrap_or(0);
    if !(-365..=365).contains(&lag_days) {
        return bad_req("lag_days 는 -365~365 범위여야 합니다");
    }

    let pool = state.db.pool();
    let page = match community_page_row_nodoc(pool, task_uuid, &session.user).await {
        Ok(Some(r)) => r,
        Ok(None) => return json_err(StatusCode::NOT_FOUND, "작업을 찾을 수 없습니다"),
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };
    let (can_edit, reason) = community_authz::decide_page_change(&session.user, &page);
    if !can_edit {
        return json_err(StatusCode::FORBIDDEN, reason);
    }

    let pred = match community_page_row_nodoc(pool, pred_uuid, &session.user).await {
        Ok(Some(r)) => r,
        Ok(None) => return json_err(StatusCode::NOT_FOUND, "선행 작업을 찾을 수 없습니다"),
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };
    let (pred_read, preason) = community_authz::decide_page_read(&session.user, &pred);
    if !pred_read || preason == "admin_all" || preason == "board_moderator" {
        return json_err(StatusCode::NOT_FOUND, "선행 작업을 찾을 수 없습니다");
    }

    let dep_cnt: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM community.task_dependencies WHERE task_id = $1",
    )
    .bind(page.id)
    .fetch_one(pool)
    .await
    .unwrap_or(0);
    if dep_cnt >= MAX_DEPENDENCIES_PER_TASK {
        return bad_req("선행 작업은 최대 30개까지 연결할 수 있습니다");
    }

    let mut tx = match pool.begin().await {
        Ok(t) => t,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    match would_create_dependency_cycle(&mut tx, page.id, pred.id).await {
        Ok(true) => {
            let _ = tx.rollback().await;
            return bad_req("순환 종속 관계(자기 참조 또는 루프)는 만들 수 없습니다");
        }
        Ok(false) => {}
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    }

    if sqlx::query(
        "INSERT INTO community.task_dependencies \
         (task_id, predecessor_id, dep_type, lag_days, created_by) \
         VALUES ($1, $2, $3, $4, $5) \
         ON CONFLICT (task_id, predecessor_id) DO UPDATE \
            SET dep_type = EXCLUDED.dep_type, lag_days = EXCLUDED.lag_days",
    )
    .bind(page.id)
    .bind(pred.id)
    .bind(&dep_type)
    .bind(lag_days)
    .bind(session.user.id)
    .execute(&mut *tx)
    .await
    .is_err()
    {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    let _ = community_insert_property_event(
        &mut *tx,
        page.id,
        "dependency",
        None,
        Some(&format!("{}:{}", pred.public_id, dep_type)),
        session.user.id,
    )
    .await;

    if body.auto_shift.unwrap_or(false) {
        let _ = auto_shift_successors_in_tx(
            &mut tx,
            pred.id,
            pred.start_date,
            pred.due_date,
            session.user.id,
        )
        .await;
    }

    if tx.commit().await.is_err() {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    let deps = load_visible_dependencies_json(pool, &page, &session.user).await;
    (StatusCode::OK, Json(json!({ "dependencies": deps }))).into_response()
}

/// `DELETE /community/api/pages/{id}/dependencies/{pred_id}` — 선후행 종속 해제.
pub async fn page_dependencies_delete(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath((id_str, pred_str)): AxumPath<(String, String)>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.write",
        "DELETE /api/pages/{id}/dependencies/{pred_id}",
        false,
        true,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };
    let Some(task_uuid) = parse_uuid_str(&id_str) else {
        return json_err(StatusCode::NOT_FOUND, "작업을 찾을 수 없습니다");
    };
    let Some(pred_uuid) = parse_uuid_str(&pred_str) else {
        return json_err(StatusCode::NOT_FOUND, "선행 작업을 찾을 수 없습니다");
    };
    let pool = state.db.pool();
    let page = match community_page_row_nodoc(pool, task_uuid, &session.user).await {
        Ok(Some(r)) => r,
        Ok(None) => return json_err(StatusCode::NOT_FOUND, "작업을 찾을 수 없습니다"),
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };
    let (can_edit, reason) = community_authz::decide_page_change(&session.user, &page);
    if !can_edit {
        return json_err(StatusCode::FORBIDDEN, reason);
    }
    let Some(pred_id) = sqlx::query_scalar::<_, i64>(
        "SELECT id FROM community.pages WHERE public_id = $1",
    )
    .bind(pred_uuid)
    .fetch_optional(pool)
    .await
    .ok()
    .flatten() else {
        return json_err(StatusCode::NOT_FOUND, "선행 작업을 찾을 수 없습니다");
    };

    let mut tx = match pool.begin().await {
        Ok(t) => t,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };
    if sqlx::query(
        "DELETE FROM community.task_dependencies WHERE task_id = $1 AND predecessor_id = $2",
    )
    .bind(page.id)
    .bind(pred_id)
    .execute(&mut *tx)
    .await
    .is_err()
    {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }
    let _ = community_insert_property_event(
        &mut *tx,
        page.id,
        "dependency",
        Some(&pred_uuid.to_string()),
        None,
        session.user.id,
    )
    .await;
    if tx.commit().await.is_err() {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    let deps = load_visible_dependencies_json(pool, &page, &session.user).await;
    (StatusCode::OK, Json(json!({ "dependencies": deps }))).into_response()
}

/// `GET /community/api/projects/{id}/baseline` — 저장된 간트 기준선 스냅샷 조회.
pub async fn project_baseline_get(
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
        "GET /api/projects/{id}/baseline",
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
    let (_proj_page, db_row) = match resolve_project_for_viewer(pool, &id_str, &session.user).await {
        Ok(v) => v,
        Err(r) => return r,
    };

    #[derive(FromRow)]
    struct BaseRow {
        captured_at: DateTime<Utc>,
        entries: Value,
        username: String,
        display_name: Option<String>,
    }
    let row = sqlx::query_as::<_, BaseRow>(
        "SELECT b.captured_at, b.entries, u.username, u.display_name \
           FROM community.project_baselines b \
           JOIN public.users u ON u.id = b.captured_by \
          WHERE b.database_id = $1",
    )
    .bind(db_row.id)
    .fetch_optional(pool)
    .await
    .ok()
    .flatten();

    (
        StatusCode::OK,
        Json(json!({
            "baseline": row.map(|b| json!({
                "captured_at": b.captured_at,
                "captured_by": {
                    "username": b.username,
                    "display_name": b.display_name.unwrap_or_else(|| b.username.clone()),
                },
                "entries": b.entries,
            }))
        })),
    )
        .into_response()
}

/// `PUT /community/api/projects/{id}/baseline` — 현재 프로젝트 가시 작업들의 일정으로 기준선 저장.
pub async fn project_baseline_put(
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
        "PUT /api/projects/{id}/baseline",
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
    let (proj_page, db_row) = match resolve_project_for_viewer(pool, &id_str, &session.user).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let (can_edit, reason) = community_authz::decide_page_change(&session.user, &proj_page);
    if !can_edit {
        return json_err(StatusCode::FORBIDDEN, reason);
    }

    #[derive(FromRow)]
    struct SnapTask {
        public_id: Uuid,
        start_date: Option<NaiveDate>,
        due_date: Option<NaiveDate>,
    }
    let tasks = sqlx::query_as::<_, SnapTask>(
        "SELECT p.public_id, p.start_date, p.due_date \
           FROM community.pages p \
          WHERE p.deleted_at IS NULL \
            AND (p.start_date IS NOT NULL OR p.due_date IS NOT NULL) \
            AND (p.database_id = $1 OR EXISTS (SELECT 1 FROM community.task_project_placements tp WHERE tp.database_id = $1 AND tp.page_id = p.id)) \
          ORDER BY p.id ASC \
          LIMIT 500",
    )
    .bind(db_row.id)
    .fetch_all(pool)
    .await
    .unwrap_or_default();

    let entries = Value::Array(
        tasks
            .into_iter()
            .map(|t| {
                json!({
                    "task_id": t.public_id,
                    "start": t.start_date,
                    "due": t.due_date,
                })
            })
            .collect(),
    );

    let captured_at: DateTime<Utc> = match sqlx::query_scalar(
        "INSERT INTO community.project_baselines (database_id, captured_by, captured_at, entries) \
         VALUES ($1, $2, now(), $3) \
         ON CONFLICT (database_id) DO UPDATE \
            SET captured_by = EXCLUDED.captured_by, \
                captured_at = now(), \
                entries = EXCLUDED.entries \
         RETURNING captured_at",
    )
    .bind(db_row.id)
    .bind(session.user.id)
    .bind(&entries)
    .fetch_one(pool)
    .await
    {
        Ok(ts) => ts,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    (
        StatusCode::OK,
        Json(json!({
            "baseline": {
                "captured_at": captured_at,
                "entries": entries,
            }
        })),
    )
        .into_response()
}

/// `POST /community/api/work/tasks/bulk` — 다중 선택 작업 일괄 실행(최대 100건, 행별 권한 검증).
pub async fn work_tasks_bulk(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    raw: Bytes,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.write",
        "POST /api/work/tasks/bulk",
        false,
        true,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let Ok(val) = serde_json::from_slice::<Value>(&raw) else {
        return bad_req("JSON 본문이 올바르지 않습니다");
    };
    let Some(obj) = val.as_object() else {
        return bad_req("JSON 객체가 필요합니다");
    };
    let Some(ids_arr) = obj.get("ids").and_then(Value::as_array) else {
        return bad_req("ids 배열이 필요합니다");
    };
    if ids_arr.is_empty() || ids_arr.len() > MAX_BULK_TASKS {
        return bad_req("일괄 실행은 한 번에 1~100개 작업만 처리할 수 있습니다");
    }
    let Some(action) = obj.get("action").and_then(Value::as_str).map(str::trim) else {
        return bad_req("action 값이 필요합니다");
    };
    if !matches!(action, "assign" | "due" | "section" | "status" | "trash") {
        return bad_req("지원하지 않는 일괄 동작입니다");
    }

    let pool = state.db.pool();
    let perms = load_user_permissions(pool, &session.user.role)
        .await
        .unwrap_or_default();

    let mut applied: Vec<String> = Vec::new();
    let mut denied: Vec<Value> = Vec::new();
    let mut triggered_rules: Vec<Value> = Vec::new();

    // action 별 파라미터 선파싱
    let mut target_assignee: Option<Option<UserRow>> = None;
    if action == "assign" {
        match obj.get("assignee") {
            None | Some(Value::Null) => target_assignee = Some(None),
            Some(Value::String(s)) if s.trim().is_empty() => target_assignee = Some(None),
            Some(Value::String(s)) => {
                let Ok(Some(u)) = community_user_by_name(pool, &s.trim().to_lowercase()).await else {
                    return bad_req("대상 사용자를 찾을 수 없습니다");
                };
                target_assignee = Some(Some(u));
            }
            _ => return bad_req("assignee 값이 올바르지 않습니다"),
        }
    }

    let mut target_due: Option<Option<NaiveDate>> = None;
    if action == "due" {
        match obj.get("due") {
            None | Some(Value::Null) => target_due = Some(None),
            Some(Value::String(s)) if s.trim().is_empty() => target_due = Some(None),
            Some(Value::String(s)) => match NaiveDate::parse_from_str(s.trim(), "%Y-%m-%d") {
                Ok(d) => target_due = Some(Some(d)),
                Err(_) => return bad_req("날짜 형식이 올바르지 않습니다(YYYY-MM-DD)"),
            },
            _ => return bad_req("due 값이 올바르지 않습니다"),
        }
    }

    let mut target_status: Option<Option<String>> = None;
    if action == "status" {
        match obj.get("status") {
            None | Some(Value::Null) => target_status = Some(None),
            Some(Value::String(s)) if s.trim().is_empty() => target_status = Some(None),
            Some(Value::String(s)) if doc::is_valid_status(s.trim()) => {
                target_status = Some(Some(s.trim().to_string()));
            }
            _ => return bad_req("status 값이 올바르지 않습니다"),
        }
    }

    let context_db_uuid = obj
        .get("database_id")
        .and_then(Value::as_str)
        .and_then(|s| parse_uuid_str(s.trim()));

    for raw_id in ids_arr {
        let Some(id_str) = raw_id.as_str() else {
            denied.push(json!({ "id": raw_id, "reason": "invalid_id" }));
            continue;
        };
        let Some(task_uuid) = parse_uuid_str(id_str.trim()) else {
            denied.push(json!({ "id": id_str, "reason": "invalid_id" }));
            continue;
        };
        let Ok(Some(row)) = community_page_row_nodoc(pool, task_uuid, &session.user).await else {
            denied.push(json!({ "id": id_str, "reason": "not_found" }));
            continue;
        };
        let (can_read, read_code) = community_authz::decide_page_read(&session.user, &row);
        if !can_read || read_code == "admin_all" || read_code == "board_moderator" {
            denied.push(json!({ "id": id_str, "reason": "not_found" }));
            continue;
        }
        let can_write_row = if action == "trash" {
            community_authz::decide_page_manage(&session.user, &row).0
        } else {
            community_authz::decide_page_change(&session.user, &row).0
        };
        if !can_write_row {
            denied.push(json!({ "id": id_str, "reason": "forbidden" }));
            continue;
        }

        match action {
            "status" => {
                let st_opt = target_status.as_ref().and_then(|o| o.as_deref());
                let completed_at_next = if st_opt == Some("done") {
                    Some(Utc::now())
                } else {
                    None
                };
                if sqlx::query(
                    "UPDATE community.pages SET status = $1, completed_at = $2 WHERE id = $3",
                )
                .bind(st_opt)
                .bind(completed_at_next)
                .bind(row.id)
                .execute(pool)
                .await
                .is_ok()
                {
                    let _ = community_insert_property_event(
                        pool,
                        row.id,
                        "status",
                        row.status.as_deref(),
                        st_opt,
                        session.user.id,
                    )
                    .await;
                    applied.push(task_uuid.to_string());
                    if row.status.as_deref() != st_opt {
                        let mut fired = crate::project_rules_handlers::run_matching_project_rules(
                            pool,
                            task_uuid,
                            &session.user,
                            &perms,
                            crate::project_rules_handlers::RuleEvent::StatusChanged {
                                old_status: row.status.as_deref(),
                                new_status: st_opt,
                            },
                        )
                        .await;
                        triggered_rules.append(&mut fired);
                    }
                } else {
                    denied.push(json!({ "id": id_str, "reason": "db_error" }));
                }
            }
            "due" => {
                let due_opt = target_due.unwrap_or(None);
                if due_opt.is_some() && row.start_date.is_some() && row.start_date > due_opt {
                    denied.push(json!({ "id": id_str, "reason": "start_after_due" }));
                    continue;
                }
                if sqlx::query("UPDATE community.pages SET due_date = $1 WHERE id = $2")
                    .bind(due_opt)
                    .bind(row.id)
                    .execute(pool)
                    .await
                    .is_ok()
                {
                    let f = row.due_date.map(|d| d.to_string());
                    let t = due_opt.map(|d| d.to_string());
                    let _ = community_insert_property_event(
                        pool,
                        row.id,
                        "due",
                        f.as_deref(),
                        t.as_deref(),
                        session.user.id,
                    )
                    .await;
                    applied.push(task_uuid.to_string());
                } else {
                    denied.push(json!({ "id": id_str, "reason": "db_error" }));
                }
            }
            "assign" => {
                let auth_actor = to_auth_user_from_row(&session.user);
                let auth_page = to_auth_page_row(&row);
                if !crate::authz::decide_page_assign(&auth_actor, &auth_page, &perms).0 {
                    denied.push(json!({ "id": id_str, "reason": "cannot_assign" }));
                    continue;
                }
                let maybe_user = target_assignee.as_ref().and_then(|o| o.as_ref());
                let new_aid = if let Some(target_u) = maybe_user {
                    let Ok(Some(tr)) = community_page_row_nodoc(pool, task_uuid, target_u).await else {
                        denied.push(json!({ "id": id_str, "reason": "target_denied" }));
                        continue;
                    };
                    let ta = to_auth_user_from_row(target_u);
                    let tp = to_auth_page_row(&tr);
                    if !crate::authz::decide_assign_target(Some(&ta), &tp, &perms).0 {
                        denied.push(json!({ "id": id_str, "reason": "target_denied" }));
                        continue;
                    }
                    Some(target_u.id)
                } else {
                    None
                };
                if sqlx::query("UPDATE community.pages SET assignee_id = $1 WHERE id = $2")
                    .bind(new_aid)
                    .bind(row.id)
                    .execute(pool)
                    .await
                    .is_ok()
                {
                    let to_u = maybe_user.map(|u| u.username.as_str());
                    let _ = community_insert_property_event(
                        pool,
                        row.id,
                        "assignee",
                        row.assignee_username.as_deref(),
                        to_u,
                        session.user.id,
                    )
                    .await;
                    applied.push(task_uuid.to_string());
                }
            }
            "section" => {
                let sec_val = obj
                    .get("section")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                let mut handled_mh = false;
                if let Some(db_u) = context_db_uuid {
                    if let Ok(Some(db_r)) = community_db_row(pool, db_u).await {
                        if row.database_id != Some(db_r.id) {
                            let old_mh: Option<String> = sqlx::query_scalar(
                                "SELECT section_value FROM community.task_project_placements WHERE page_id = $1 AND database_id = $2",
                            )
                            .bind(row.id)
                            .bind(db_r.id)
                            .fetch_optional(pool)
                            .await
                            .ok()
                            .flatten()
                            .flatten();
                            let _ = sqlx::query(
                                "UPDATE community.task_project_placements \
                                    SET section_value = $3 \
                                  WHERE page_id = $1 AND database_id = $2",
                            )
                            .bind(row.id)
                            .bind(db_r.id)
                            .bind(&sec_val)
                            .execute(pool)
                            .await;
                            applied.push(task_uuid.to_string());
                            if old_mh.as_deref().unwrap_or("") != sec_val.as_deref().unwrap_or("") {
                                let mut fired = crate::project_rules_handlers::run_matching_project_rules(
                                    pool,
                                    task_uuid,
                                    &session.user,
                                    &perms,
                                    crate::project_rules_handlers::RuleEvent::SectionChanged {
                                        database_id: db_r.id,
                                        old_section: old_mh.as_deref(),
                                        new_section: sec_val.as_deref(),
                                    },
                                )
                                .await;
                                triggered_rules.append(&mut fired);
                            }
                            handled_mh = true;
                        }
                    }
                }
                if handled_mh {
                    continue;
                }
                let mut props = row
                    .properties
                    .as_ref()
                    .and_then(Value::as_object)
                    .cloned()
                    .unwrap_or_default();
                let old_sec = props
                    .get("section")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                if let Some(ref sv) = sec_val {
                    props.insert("section".to_string(), Value::String(sv.clone()));
                } else {
                    props.remove("section");
                }
                if sqlx::query("UPDATE community.pages SET properties = $1 WHERE id = $2")
                    .bind(Value::Object(props))
                    .bind(row.id)
                    .execute(pool)
                    .await
                    .is_ok()
                {
                    applied.push(task_uuid.to_string());
                    if let Some(primary_db_id) = row.database_id {
                        if old_sec.as_deref().unwrap_or("") != sec_val.as_deref().unwrap_or("") {
                            let mut fired = crate::project_rules_handlers::run_matching_project_rules(
                                pool,
                                task_uuid,
                                &session.user,
                                &perms,
                                crate::project_rules_handlers::RuleEvent::SectionChanged {
                                    database_id: primary_db_id,
                                    old_section: old_sec.as_deref(),
                                    new_section: sec_val.as_deref(),
                                },
                            )
                            .await;
                            triggered_rules.append(&mut fired);
                        }
                    }
                }
            }
            "trash" => {
                if sqlx::query(
                    "UPDATE community.pages \
                        SET deleted_at = now(), deleted_by = $2, purge_after = now() + interval '30 days' \
                      WHERE id = $1 AND deleted_at IS NULL",
                )
                .bind(row.id)
                .bind(session.user.id)
                .execute(pool)
                .await
                .is_ok()
                {
                    applied.push(task_uuid.to_string());
                }
            }
            _ => {}
        }
    }

    (
        StatusCode::OK,
        Json(json!({
            "applied": applied,
            "denied": denied,
            "triggered_rules": triggered_rules,
        })),
    )
        .into_response()
}

/// `POST /community/api/pages/{id}/duplicate` — 작업(제목/속성/본문/협업자)을 같은 위치에 사본으로 복제.
pub async fn page_duplicate(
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
        "POST /api/pages/{id}/duplicate",
        false,
        true,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };
    let Some(task_uuid) = parse_uuid_str(&id_str) else {
        return json_err(StatusCode::NOT_FOUND, "작업을 찾을 수 없습니다");
    };
    let pool = state.db.pool();
    let row = match community_page_row(pool, task_uuid, &session.user).await {
        Ok(Some(r)) => r,
        Ok(None) => return json_err(StatusCode::NOT_FOUND, "작업을 찾을 수 없습니다"),
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };
    let (can_read, read_code) = community_authz::decide_page_read(&session.user, &row);
    if !can_read || read_code == "admin_all" || read_code == "board_moderator" {
        return json_err(StatusCode::NOT_FOUND, "작업을 찾을 수 없습니다");
    }
    let Some(space) = crate::shared_sql::community_space_row(pool, row.space_id).await.ok().flatten() else {
        return json_err(StatusCode::NOT_FOUND, "공간을 찾을 수 없습니다");
    };
    if !community_authz::decide_space_create_page(&session.user, &space).0 {
        return json_err(StatusCode::FORBIDDEN, "복제 권한이 없습니다");
    }
    if let Some(pid) = row.parent_page_id {
        if let Ok(Some(parent_row)) = community_page_row_by_id(pool, pid, &session.user, false, false, false).await {
            if !community_authz::decide_page_change(&session.user, &parent_row).0 {
                return json_err(StatusCode::FORBIDDEN, "상위 위치 편집 권한이 없습니다");
            }
        }
    }

    let copy_title = format!("{} (사본)", row.title)
        .chars()
        .take(doc::MAX_TITLE_CHARS)
        .collect::<String>();
    let doc_val = row.doc.clone().unwrap_or_else(doc::empty_doc);
    let extracted = doc::extract_doc(&doc_val);
    let (tsv_input, _) = index_text(&[&copy_title, &extracted.plain_text]);

    let mut tx = match pool.begin().await {
        Ok(t) => t,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };
    let position = community_next_position(&mut *tx, row.space_id, row.parent_page_id)
        .await
        .unwrap_or(0);
    let next_status = if row.status.as_deref() == Some("done") {
        Some("todo".to_string())
    } else {
        row.status.clone()
    };

    #[derive(FromRow)]
    struct CreatedCopy {
        id: i64,
        public_id: Uuid,
    }
    let created = match sqlx::query_as::<_, CreatedCopy>(
        "INSERT INTO community.pages \
         (space_id, parent_page_id, position, title, icon, font, visibility, doc, doc_version, \
          plain_text, search_tsv, block_count, status, due_date, start_date, work_item_type, \
          database_id, properties, author_id, last_edited_by) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, 1, $9, to_tsvector('simple', $10), $11, \
                 $12, $13, $14, $15, $16, $17, $18, $18) \
         RETURNING id, public_id",
    )
    .bind(row.space_id)
    .bind(row.parent_page_id)
    .bind(position)
    .bind(&copy_title)
    .bind(&row.icon)
    .bind(&row.font)
    .bind(&row.visibility)
    .bind(&doc_val)
    .bind(&extracted.plain_text)
    .bind(&tsv_input)
    .bind(extracted.block_count as i32)
    .bind(&next_status)
    .bind(row.due_date)
    .bind(row.start_date)
    .bind(&row.work_item_type)
    .bind(row.database_id)
    .bind(&row.properties)
    .bind(session.user.id)
    .fetch_one(&mut *tx)
    .await
    {
        Ok(c) => c,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    if community_rewrite_derived(&mut tx, created.id, &extracted.block_rows, &extracted.link_refs)
        .await
        .is_err()
    {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    let _ = sqlx::query(
        "INSERT INTO community.task_collaborators (page_id, user_id, added_by) \
         SELECT $1, user_id, $2 FROM community.task_collaborators WHERE page_id = $3 \
         ON CONFLICT DO NOTHING",
    )
    .bind(created.id)
    .bind(session.user.id)
    .bind(row.id)
    .execute(&mut *tx)
    .await;

    if tx.commit().await.is_err() {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    (
        StatusCode::CREATED,
        Json(json!({
            "page": {
                "id": created.public_id,
                "public_id": created.public_id,
                "title": copy_title,
                "status": next_status,
                "work_item_type": row.work_item_type,
            }
        })),
    )
        .into_response()
}

/// 보조: 날짜 문자열 파싱 + `project_section_prop` 미사용 경고 방지.
pub fn parse_date_opt(raw: &str) -> Option<NaiveDate> {
    let t = raw.trim();
    if t.is_empty() {
        return None;
    }
    NaiveDate::parse_from_str(t, "%Y-%m-%d").ok()
}

pub fn default_section_schema_ref() -> crate::db_props::PropDef {
    project_section_prop()
}

pub fn parse_row_props_map(props: Option<&Value>, schema_raw: Option<&Value>) -> Map<String, Value> {
    let schema = crate::db_props::community_db_schema_of(schema_raw);
    let _ = find_prop(&schema, "section");
    community_db_values_out(&schema, props)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn idempotency_hash_is_deterministic_across_key_order() {
        let a = json!({ "b": 2, "a": { "y": true, "x": 1 } });
        let b = json!({ "a": { "x": 1, "y": true }, "b": 2 });
        assert_eq!(request_body_hash(&a), request_body_hash(&b));
        assert_eq!(request_body_hash(&a).len(), 64);
    }

    #[test]
    fn calc_shifted_dates_handles_fs_ss_ff_sf_and_preserves_duration() {
        let p_s = NaiveDate::from_ymd_opt(2026, 12, 10);
        let p_d = NaiveDate::from_ymd_opt(2026, 12, 12);
        let s_s = NaiveDate::from_ymd_opt(2026, 12, 11);
        let s_d = NaiveDate::from_ymd_opt(2026, 12, 13);

        // FS(lag=0): successor min_start = 12-13, dur = 2d -> 12-13..12-15
        let fs = calc_shifted_dates(p_s, p_d, s_s, s_d, "FS", 0);
        assert_eq!(
            fs,
            Some((
                NaiveDate::from_ymd_opt(2026, 12, 13),
                NaiveDate::from_ymd_opt(2026, 12, 15)
            ))
        );

        // SS(lag=2): p_s + 2 = 12-12 -> 12-12..12-14
        let ss = calc_shifted_dates(p_s, p_d, s_s, s_d, "SS", 2);
        assert_eq!(
            ss,
            Some((
                NaiveDate::from_ymd_opt(2026, 12, 12),
                NaiveDate::from_ymd_opt(2026, 12, 14)
            ))
        );

        // FF(lag=3): min_due = 12-15 -> 12-13..12-15
        let ff = calc_shifted_dates(p_s, p_d, s_s, s_d, "FF", 3);
        assert_eq!(
            ff,
            Some((
                NaiveDate::from_ymd_opt(2026, 12, 13),
                NaiveDate::from_ymd_opt(2026, 12, 15)
            ))
        );

        // SF(lag=5): min_due = 12-15 -> 12-13..12-15
        let sf = calc_shifted_dates(p_s, p_d, s_s, s_d, "SF", 5);
        assert_eq!(
            sf,
            Some((
                NaiveDate::from_ymd_opt(2026, 12, 13),
                NaiveDate::from_ymd_opt(2026, 12, 15)
            ))
        );

        // Already satisfied -> None
        let ok = calc_shifted_dates(
            p_s,
            p_d,
            NaiveDate::from_ymd_opt(2026, 12, 15),
            NaiveDate::from_ymd_opt(2026, 12, 16),
            "FS",
            0,
        );
        assert_eq!(ok, None);
    }
}

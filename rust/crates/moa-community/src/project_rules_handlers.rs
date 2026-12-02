//! Asana 스타일 프로젝트 자동화 규칙 (`community.project_rules` · `community.project_rule_runs`).
//!
//! 설계 불변식:
//! - 단일 패스 비재귀 실행: 규칙 동작이 DB를 수정할 때 규칙 엔진을 재호출하지 않아 무한 루프가 발생하지 않는다.
//! - 권한 재검증: 규칙 생성/수정/삭제는 프로젝트 편집 권한(`decide_page_change`),
//!   `set_assignee` 실행은 대상 작업의 `decide_assign_target` 을 실행 시점에 다시 확인한다.
//! - 불변 실행 로그(`C:S-14`): `project_rule_runs` 에는 INSERT/SELECT 만 수행하며 감사 로그 detail 에 금지 키를 쓰지 않는다.

use std::collections::HashSet;

use axum::extract::{Extension, Path as AxumPath, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use chrono::{DateTime, Duration, Utc};
use serde::Deserialize;
use serde_json::{json, Map, Value};
use sqlx::{FromRow, PgPool};
use uuid::Uuid;

use moa_core::authz::PermissionSpec;
use moa_core::RequestContext;
use moa_db::models::UserRow;

use crate::comments_notify::community_notify;
use crate::context::{
    audit_community, bad_req, json_err, parse_uuid_str, require_community, CommunityState,
};
use crate::db_props::{
    community_db_row, community_db_schema_of, community_user_by_name, is_valid_username_token,
    to_auth_page_row, to_auth_user_from_row, DbRow, COMMUNITY_STATUSES, SECTION_KEY,
};
use crate::shared_sql::{
    community_authz, community_insert_property_event, community_page_row_by_id,
    community_page_row_nodoc, community_page_rows_nodoc, PageRow,
};
use crate::work_asana_handlers::resolve_project_for_viewer;

pub const MAX_RULES_PER_PROJECT: i64 = 50;
pub const MAX_RULE_NAME_CHARS: usize = 120;
pub const MAX_SECTION_NAME_CHARS: usize = 60;
pub const MAX_COMMENT_BODY_CHARS: usize = 1000;
pub const MAX_ACTIONS_PER_RULE: usize = 5;

#[derive(Debug, Clone)]
pub enum RuleEvent<'a> {
    StatusChanged {
        old_status: Option<&'a str>,
        new_status: Option<&'a str>,
    },
    SectionChanged {
        database_id: i64,
        old_section: Option<&'a str>,
        new_section: Option<&'a str>,
    },
    TaskAdded {
        database_id: i64,
        section: Option<&'a str>,
    },
}

fn keys_allowed(obj: &Map<String, Value>, allowed: &[&str]) -> bool {
    obj.keys().all(|k| allowed.contains(&k.as_str()))
}

fn norm_section(opt: Option<&str>) -> &str {
    match opt {
        Some(s) => s.trim(),
        None => "",
    }
}

fn section_options_of(db_row: &DbRow) -> Vec<String> {
    let schema = community_db_schema_of(Some(&db_row.schema));
    schema
        .into_iter()
        .find(|p| p.key == SECTION_KEY)
        .and_then(|p| p.options)
        .unwrap_or_default()
}

fn section_label_or_none(sec: &str) -> &str {
    if sec.trim().is_empty() {
        "섹션 없음"
    } else {
        sec.trim()
    }
}

fn status_ko_label(st: &str) -> &'static str {
    match st {
        "todo" => "할 일",
        "doing" => "진행 중",
        "review" => "검토 중",
        "done" => "완료",
        "hold" => "보류",
        _ => "미지정",
    }
}

pub fn validate_trigger(raw: &Value) -> Result<Value, String> {
    let Some(obj) = raw.as_object() else {
        return Err("트리거 형식이 올바르지 않습니다".to_string());
    };
    let Some(kind) = obj.get("type").and_then(Value::as_str).map(str::trim) else {
        return Err("트리거 종류(type)를 지정하세요".to_string());
    };
    match kind {
        "completion_changed" => {
            if !keys_allowed(obj, &["type", "to"]) {
                return Err("완료 상태 트리거에 허용되지 않은 필드가 있습니다".to_string());
            }
            let Some(to) = obj.get("to").and_then(Value::as_str).map(str::trim) else {
                return Err("완료 상태 조건(to)을 고르세요".to_string());
            };
            if !matches!(to, "done" | "incomplete") {
                return Err("완료 상태 조건은 done 또는 incomplete 이어야 합니다".to_string());
            }
            Ok(json!({ "type": "completion_changed", "to": to }))
        }
        "status_changed" => {
            if !keys_allowed(obj, &["type", "to"]) {
                return Err("상태 변경 트리거에 허용되지 않은 필드가 있습니다".to_string());
            }
            let Some(to) = obj.get("to").and_then(Value::as_str).map(str::trim) else {
                return Err("대상 상태(to)를 고르세요".to_string());
            };
            if !COMMUNITY_STATUSES.contains(&to) {
                return Err("상태 값이 올바르지 않습니다".to_string());
            }
            Ok(json!({ "type": "status_changed", "to": to }))
        }
        "section_changed" => {
            if !keys_allowed(obj, &["type", "section"]) {
                return Err("섹션 이동 트리거에 허용되지 않은 필드가 있습니다".to_string());
            }
            let Some(sec_raw) = obj.get("section").and_then(Value::as_str) else {
                return Err("대상 섹션을 지정하세요".to_string());
            };
            let sec = sec_raw.trim();
            if sec.chars().count() > MAX_SECTION_NAME_CHARS {
                return Err("섹션 이름이 너무 깁니다".to_string());
            }
            Ok(json!({ "type": "section_changed", "section": sec }))
        }
        "task_added" => {
            if !keys_allowed(obj, &["type", "section"]) {
                return Err("새 작업 트리거에 허용되지 않은 필드가 있습니다".to_string());
            }
            let sec_val = match obj.get("section") {
                None | Some(Value::Null) => Value::Null,
                Some(Value::String(s)) => {
                    let t = s.trim();
                    if t.chars().count() > MAX_SECTION_NAME_CHARS {
                        return Err("섹션 이름이 너무 깁니다".to_string());
                    }
                    Value::String(t.to_string())
                }
                _ => return Err("섹션 값이 올바르지 않습니다".to_string()),
            };
            Ok(json!({ "type": "task_added", "section": sec_val }))
        }
        _ => Err("지원하지 않는 트리거 종류입니다".to_string()),
    }
}

pub fn validate_actions(raw: &Value, section_options: &[String]) -> Result<Vec<Value>, String> {
    let Some(arr) = raw.as_array() else {
        return Err("동작(actions)은 배열이어야 합니다".to_string());
    };
    if arr.is_empty() || arr.len() > MAX_ACTIONS_PER_RULE {
        return Err("규칙 동작은 1~5개까지 지정할 수 있습니다".to_string());
    }
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let Some(obj) = item.as_object() else {
            return Err("동작 항목 형식이 올바르지 않습니다".to_string());
        };
        let Some(kind) = obj.get("type").and_then(Value::as_str).map(str::trim) else {
            return Err("동작 종류(type)를 지정하세요".to_string());
        };
        match kind {
            "move_section" => {
                if !keys_allowed(obj, &["type", "section"]) {
                    return Err("섹션 이동 동작에 허용되지 않은 필드가 있습니다".to_string());
                }
                let Some(sec_raw) = obj.get("section").and_then(Value::as_str) else {
                    return Err("이동할 섹션을 고르세요".to_string());
                };
                let sec = sec_raw.trim();
                if sec.chars().count() > MAX_SECTION_NAME_CHARS {
                    return Err("섹션 이름이 너무 깁니다".to_string());
                }
                if !sec.is_empty() && !section_options.iter().any(|o| o == sec) {
                    return Err(format!(
                        "섹션 '{sec}' 을(를) 프로젝트에서 찾을 수 없습니다. 먼저 섹션을 추가하세요"
                    ));
                }
                out.push(json!({ "type": "move_section", "section": sec }));
            }
            "set_status" => {
                if !keys_allowed(obj, &["type", "status"]) {
                    return Err("상태 변경 동작에 허용되지 않은 필드가 있습니다".to_string());
                }
                let Some(st) = obj.get("status").and_then(Value::as_str).map(str::trim) else {
                    return Err("변경할 상태를 고르세요".to_string());
                };
                if !COMMUNITY_STATUSES.contains(&st) {
                    return Err("상태 값이 올바르지 않습니다".to_string());
                }
                out.push(json!({ "type": "set_status", "status": st }));
            }
            "set_assignee" => {
                if !keys_allowed(obj, &["type", "username"]) {
                    return Err("담당자 지정 동작에 허용되지 않은 필드가 있습니다".to_string());
                }
                let uname_val = match obj.get("username") {
                    None | Some(Value::Null) => Value::Null,
                    Some(Value::String(s)) => {
                        let t = s.trim().to_ascii_lowercase();
                        if t.is_empty() {
                            Value::Null
                        } else {
                            if !is_valid_username_token(&t) {
                                return Err("담당자 아이디 형식이 올바르지 않습니다".to_string());
                            }
                            Value::String(t)
                        }
                    }
                    _ => return Err("담당자 값이 올바르지 않습니다".to_string()),
                };
                out.push(json!({ "type": "set_assignee", "username": uname_val }));
            }
            "set_due_offset" => {
                if !keys_allowed(obj, &["type", "days"]) {
                    return Err("마감일 설정 동작에 허용되지 않은 필드가 있습니다".to_string());
                }
                let Some(days) = obj.get("days").and_then(Value::as_i64) else {
                    return Err("마감일 오프셋(days)은 정수여야 합니다".to_string());
                };
                if !(0..=365).contains(&days) {
                    return Err("마감일 오프셋은 0~365일 사이여야 합니다".to_string());
                }
                out.push(json!({ "type": "set_due_offset", "days": days }));
            }
            "add_comment" => {
                if !keys_allowed(obj, &["type", "body"]) {
                    return Err("댓글 추가 동작에 허용되지 않은 필드가 있습니다".to_string());
                }
                let Some(body_raw) = obj.get("body").and_then(Value::as_str) else {
                    return Err("댓글 내용을 입력하세요".to_string());
                };
                let body = body_raw.trim();
                let chars = body.chars().count();
                if chars == 0 || chars > MAX_COMMENT_BODY_CHARS {
                    return Err("자동 댓글은 1~1000자로 입력하세요".to_string());
                }
                out.push(json!({ "type": "add_comment", "body": body }));
            }
            _ => return Err("지원하지 않는 동작 종류입니다".to_string()),
        }
    }
    Ok(out)
}

pub fn auto_rule_name(trigger: &Value, actions: &[Value]) -> String {
    let t_part = match trigger.get("type").and_then(Value::as_str) {
        Some("completion_changed") => {
            if trigger.get("to").and_then(Value::as_str) == Some("incomplete") {
                "작업 완료 취소 시".to_string()
            } else {
                "작업 완료 시".to_string()
            }
        }
        Some("status_changed") => {
            let to = trigger.get("to").and_then(Value::as_str).unwrap_or("");
            format!("상태 '{}' 변경 시", status_ko_label(to))
        }
        Some("section_changed") => {
            let sec = trigger.get("section").and_then(Value::as_str).unwrap_or("");
            format!("'{}' 섹션 이동 시", section_label_or_none(sec))
        }
        Some("task_added") => match trigger.get("section").and_then(Value::as_str) {
            Some(sec) => format!("'{}' 섹션에 작업 추가 시", section_label_or_none(sec)),
            None => "새 작업 추가 시".to_string(),
        },
        _ => "규칙 조건 충족 시".to_string(),
    };

    let a_part = match actions.first().and_then(Value::as_object) {
        Some(a) => match a.get("type").and_then(Value::as_str) {
            Some("move_section") => {
                let sec = a.get("section").and_then(Value::as_str).unwrap_or("");
                format!("'{}' 섹션으로 이동", section_label_or_none(sec))
            }
            Some("set_status") => {
                let st = a.get("status").and_then(Value::as_str).unwrap_or("");
                format!("상태를 '{}'로 변경", status_ko_label(st))
            }
            Some("set_assignee") => match a.get("username").and_then(Value::as_str) {
                Some(u) => format!("담당자를 {} 님으로 지정", u),
                None => "담당자 지정 해제".to_string(),
            },
            Some("set_due_offset") => {
                let d = a.get("days").and_then(Value::as_i64).unwrap_or(0);
                if d == 0 {
                    "마감일을 오늘로 설정".to_string()
                } else {
                    format!("마감일을 {}일 뒤로 설정", d)
                }
            }
            Some("add_comment") => "자동 댓글 남기기".to_string(),
            _ => "동작 실행".to_string(),
        },
        None => "동작 실행".to_string(),
    };

    let extra = if actions.len() > 1 {
        format!(" 외 {}건", actions.len() - 1)
    } else {
        String::new()
    };
    format!("{t_part} {a_part}{extra}")
        .chars()
        .take(MAX_RULE_NAME_CHARS)
        .collect()
}

pub fn evaluate_rule_trigger(trigger: &Value, event: &RuleEvent<'_>) -> bool {
    let Some(t_type) = trigger.get("type").and_then(Value::as_str) else {
        return false;
    };
    match (t_type, event) {
        (
            "completion_changed",
            RuleEvent::StatusChanged {
                old_status,
                new_status,
            },
        ) => {
            let was_done = *old_status == Some("done");
            let is_done = *new_status == Some("done");
            if was_done == is_done {
                return false;
            }
            match trigger.get("to").and_then(Value::as_str) {
                Some("done") => is_done,
                Some("incomplete") => !is_done,
                _ => false,
            }
        }
        (
            "status_changed",
            RuleEvent::StatusChanged {
                old_status,
                new_status,
            },
        ) => {
            if *old_status == *new_status {
                return false;
            }
            let Some(want) = trigger.get("to").and_then(Value::as_str) else {
                return false;
            };
            *new_status == Some(want)
        }
        (
            "section_changed",
            RuleEvent::SectionChanged {
                old_section,
                new_section,
                ..
            },
        ) => {
            let old_norm = norm_section(*old_section);
            let new_norm = norm_section(*new_section);
            if old_norm == new_norm {
                return false;
            }
            let want = norm_section(trigger.get("section").and_then(Value::as_str));
            new_norm == want
        }
        ("task_added", RuleEvent::TaskAdded { section, .. }) => match trigger.get("section") {
            None | Some(Value::Null) => true,
            Some(Value::String(want_raw)) => norm_section(*section) == want_raw.trim(),
            _ => false,
        },
        _ => false,
    }
}

#[derive(FromRow)]
struct ProjectRuleListRow {
    public_id: Uuid,
    name: String,
    is_enabled: bool,
    trigger: Value,
    actions: Value,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    run_count: i64,
    last_run_at: Option<DateTime<Utc>>,
    last_status: Option<String>,
}

fn rule_summary_json(r: &ProjectRuleListRow) -> Value {
    json!({
        "id": r.public_id,
        "name": r.name,
        "is_enabled": r.is_enabled,
        "trigger": r.trigger,
        "actions": r.actions,
        "run_count": r.run_count,
        "last_run_at": r.last_run_at,
        "last_status": r.last_status,
        "created_at": r.created_at,
        "updated_at": r.updated_at,
    })
}

async fn load_rule_row_json(pool: &PgPool, rule_id: i64) -> Option<Value> {
    let row = sqlx::query_as::<_, ProjectRuleListRow>(
        "SELECT r.public_id, r.name, r.is_enabled, r.trigger, r.actions, \
                r.created_at, r.updated_at, \
                COALESCE(rs.cnt, 0)::bigint AS run_count, \
                rs.last_at AS last_run_at, \
                rs.last_st AS last_status \
           FROM community.project_rules r \
           LEFT JOIN LATERAL ( \
               SELECT count(*)::bigint AS cnt, \
                      max(created_at) AS last_at, \
                      (ARRAY_AGG(status ORDER BY id DESC))[1] AS last_st \
                 FROM community.project_rule_runs rr \
                WHERE rr.rule_id = r.id \
           ) rs ON true \
          WHERE r.id = $1 AND r.deleted_at IS NULL",
    )
    .bind(rule_id)
    .fetch_optional(pool)
    .await
    .ok()
    .flatten()?;
    Some(rule_summary_json(&row))
}

/// `GET /community/api/projects/{id}/rules` — 프로젝트 자동화 규칙 목록 및 섹션 메타 조회.
pub async fn project_rules_list(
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
        "GET /api/projects/{id}/rules",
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
    let (proj_page, db_row) = match resolve_project_for_viewer(pool, &id_str, &session.user).await
    {
        Ok(v) => v,
        Err(r) => return r,
    };
    let can_manage = community_authz::decide_page_change(&session.user, &proj_page).0;
    let sections = section_options_of(&db_row);

    let rows = sqlx::query_as::<_, ProjectRuleListRow>(
        "SELECT r.public_id, r.name, r.is_enabled, r.trigger, r.actions, \
                r.created_at, r.updated_at, \
                COALESCE(rs.cnt, 0)::bigint AS run_count, \
                rs.last_at AS last_run_at, \
                rs.last_st AS last_status \
           FROM community.project_rules r \
           LEFT JOIN LATERAL ( \
               SELECT count(*)::bigint AS cnt, \
                      max(created_at) AS last_at, \
                      (ARRAY_AGG(status ORDER BY id DESC))[1] AS last_st \
                 FROM community.project_rule_runs rr \
                WHERE rr.rule_id = r.id \
           ) rs ON true \
          WHERE r.database_id = $1 AND r.deleted_at IS NULL \
          ORDER BY r.id ASC",
    )
    .bind(db_row.id)
    .fetch_all(pool)
    .await
    .unwrap_or_default();

    let rules: Vec<Value> = rows.iter().map(rule_summary_json).collect();

    (
        StatusCode::OK,
        Json(json!({
            "project": {
                "id": proj_page.public_id,
                "database_id": db_row.public_id,
                "title": proj_page.title,
                "color": db_row.color,
            },
            "sections": sections,
            "can_manage": can_manage,
            "rules": rules,
        })),
    )
        .into_response()
}

#[derive(Debug, Deserialize)]
pub struct CreateProjectRuleBody {
    pub name: Option<String>,
    pub is_enabled: Option<bool>,
    pub trigger: Value,
    pub actions: Value,
}

/// `POST /community/api/projects/{id}/rules` — 프로젝트 자동화 규칙 생성.
pub async fn project_rules_create(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(id_str): AxumPath<String>,
    Json(body): Json<CreateProjectRuleBody>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.write",
        "POST /api/projects/{id}/rules",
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
    let (proj_page, db_row) = match resolve_project_for_viewer(pool, &id_str, &session.user).await
    {
        Ok(v) => v,
        Err(r) => return r,
    };
    let (can_edit, reason) = community_authz::decide_page_change(&session.user, &proj_page);
    if !can_edit {
        return json_err(StatusCode::FORBIDDEN, reason);
    }

    let existing_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM community.project_rules WHERE database_id = $1 AND deleted_at IS NULL",
    )
    .bind(db_row.id)
    .fetch_one(pool)
    .await
    .unwrap_or(0);
    if existing_count >= MAX_RULES_PER_PROJECT {
        return bad_req("프로젝트당 자동화 규칙은 50개까지 만들 수 있습니다");
    }

    let trigger = match validate_trigger(&body.trigger) {
        Ok(v) => v,
        Err(msg) => return bad_req(&msg),
    };
    let section_options = section_options_of(&db_row);
    let actions = match validate_actions(&body.actions, &section_options) {
        Ok(v) => v,
        Err(msg) => return bad_req(&msg),
    };
    let name = body
        .name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.chars().take(MAX_RULE_NAME_CHARS).collect::<String>())
        .unwrap_or_else(|| auto_rule_name(&trigger, &actions));
    let is_enabled = body.is_enabled.unwrap_or(true);
    let actions_val = Value::Array(actions);

    #[derive(FromRow)]
    struct CreatedRule {
        id: i64,
        public_id: Uuid,
    }
    let created = match sqlx::query_as::<_, CreatedRule>(
        "INSERT INTO community.project_rules \
         (database_id, name, is_enabled, trigger, actions, created_by, updated_by) \
         VALUES ($1, $2, $3, $4, $5, $6, $6) \
         RETURNING id, public_id",
    )
    .bind(db_row.id)
    .bind(&name)
    .bind(is_enabled)
    .bind(&trigger)
    .bind(&actions_val)
    .bind(session.user.id)
    .fetch_one(pool)
    .await
    {
        Ok(c) => c,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "규칙을 저장하지 못했습니다"),
    };

    audit_community(
        &state,
        &ctx,
        Some(&session.user),
        "project.rule.create",
        Some("project_rule"),
        Some(created.id),
        Some(&name),
        "allow",
        None,
        Some(&json!({
            "public_id": proj_page.public_id.to_string(),
            "rule_id": created.public_id.to_string(),
            "database_id": db_row.public_id.to_string(),
        })),
        "프로젝트 자동화 규칙 생성",
    )
    .await;

    let rule_json = load_rule_row_json(pool, created.id)
        .await
        .unwrap_or_else(|| json!({ "id": created.public_id, "name": name }));
    (StatusCode::CREATED, Json(json!({ "rule": rule_json }))).into_response()
}

#[derive(Debug, Deserialize)]
pub struct UpdateProjectRuleBody {
    pub name: Option<String>,
    pub is_enabled: Option<bool>,
    pub trigger: Option<Value>,
    pub actions: Option<Value>,
}

/// `PATCH /community/api/projects/{id}/rules/{rule_id}` — 프로젝트 자동화 규칙 수정/활성 토글.
pub async fn project_rules_update(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath((id_str, rule_id_str)): AxumPath<(String, String)>,
    Json(body): Json<UpdateProjectRuleBody>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.write",
        "PATCH /api/projects/{id}/rules/{rule_id}",
        false,
        true,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let Some(rule_uuid) = parse_uuid_str(&rule_id_str) else {
        return json_err(StatusCode::NOT_FOUND, "규칙을 찾을 수 없습니다");
    };
    let pool = state.db.pool();
    let (proj_page, db_row) = match resolve_project_for_viewer(pool, &id_str, &session.user).await
    {
        Ok(v) => v,
        Err(r) => return r,
    };
    let (can_edit, reason) = community_authz::decide_page_change(&session.user, &proj_page);
    if !can_edit {
        return json_err(StatusCode::FORBIDDEN, reason);
    }

    #[derive(FromRow)]
    struct ExistingRule {
        id: i64,
        name: String,
        is_enabled: bool,
        trigger: Value,
        actions: Value,
    }
    let Some(existing) = sqlx::query_as::<_, ExistingRule>(
        "SELECT id, name, is_enabled, trigger, actions \
           FROM community.project_rules \
          WHERE database_id = $1 AND public_id = $2 AND deleted_at IS NULL",
    )
    .bind(db_row.id)
    .bind(rule_uuid)
    .fetch_optional(pool)
    .await
    .ok()
    .flatten() else {
        return json_err(StatusCode::NOT_FOUND, "규칙을 찾을 수 없습니다");
    };

    let section_options = section_options_of(&db_row);
    let next_trigger = match body.trigger {
        Some(ref raw) => match validate_trigger(raw) {
            Ok(v) => v,
            Err(msg) => return bad_req(&msg),
        },
        None => existing.trigger.clone(),
    };
    let next_actions_vec = match body.actions {
        Some(ref raw) => match validate_actions(raw, &section_options) {
            Ok(v) => v,
            Err(msg) => return bad_req(&msg),
        },
        None => existing.actions.as_array().cloned().unwrap_or_default(),
    };
    let next_name = match body.name {
        Some(ref n) => {
            let trimmed = n.trim();
            if trimmed.is_empty() {
                auto_rule_name(&next_trigger, &next_actions_vec)
            } else {
                trimmed.chars().take(MAX_RULE_NAME_CHARS).collect()
            }
        }
        None => existing.name.clone(),
    };
    let next_enabled = body.is_enabled.unwrap_or(existing.is_enabled);
    let next_actions_val = Value::Array(next_actions_vec);

    if sqlx::query(
        "UPDATE community.project_rules \
            SET name = $2, is_enabled = $3, trigger = $4, actions = $5, \
                updated_by = $6, updated_at = now() \
          WHERE id = $1 AND deleted_at IS NULL",
    )
    .bind(existing.id)
    .bind(&next_name)
    .bind(next_enabled)
    .bind(&next_trigger)
    .bind(&next_actions_val)
    .bind(session.user.id)
    .execute(pool)
    .await
    .is_err()
    {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "규칙을 수정하지 못했습니다");
    }

    audit_community(
        &state,
        &ctx,
        Some(&session.user),
        "project.rule.update",
        Some("project_rule"),
        Some(existing.id),
        Some(&next_name),
        "allow",
        None,
        Some(&json!({
            "public_id": proj_page.public_id.to_string(),
            "rule_id": rule_uuid.to_string(),
            "database_id": db_row.public_id.to_string(),
        })),
        "프로젝트 자동화 규칙 수정",
    )
    .await;

    let rule_json = load_rule_row_json(pool, existing.id)
        .await
        .unwrap_or_else(|| json!({ "id": rule_uuid, "name": next_name }));
    (StatusCode::OK, Json(json!({ "rule": rule_json }))).into_response()
}

/// `DELETE /community/api/projects/{id}/rules/{rule_id}` — 프로젝트 자동화 규칙 논리 삭제.
pub async fn project_rules_delete(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath((id_str, rule_id_str)): AxumPath<(String, String)>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.write",
        "DELETE /api/projects/{id}/rules/{rule_id}",
        false,
        true,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let Some(rule_uuid) = parse_uuid_str(&rule_id_str) else {
        return json_err(StatusCode::NOT_FOUND, "규칙을 찾을 수 없습니다");
    };
    let pool = state.db.pool();
    let (proj_page, db_row) = match resolve_project_for_viewer(pool, &id_str, &session.user).await
    {
        Ok(v) => v,
        Err(r) => return r,
    };
    let (can_edit, reason) = community_authz::decide_page_change(&session.user, &proj_page);
    if !can_edit {
        return json_err(StatusCode::FORBIDDEN, reason);
    }

    #[derive(FromRow)]
    struct DelTarget {
        id: i64,
        name: String,
    }
    let Some(target) = sqlx::query_as::<_, DelTarget>(
        "UPDATE community.project_rules \
            SET deleted_at = now(), deleted_by = $3, updated_by = $3, updated_at = now() \
          WHERE database_id = $1 AND public_id = $2 AND deleted_at IS NULL \
         RETURNING id, name",
    )
    .bind(db_row.id)
    .bind(rule_uuid)
    .bind(session.user.id)
    .fetch_optional(pool)
    .await
    .ok()
    .flatten() else {
        return json_err(StatusCode::NOT_FOUND, "규칙을 찾을 수 없습니다");
    };

    audit_community(
        &state,
        &ctx,
        Some(&session.user),
        "project.rule.delete",
        Some("project_rule"),
        Some(target.id),
        Some(&target.name),
        "allow",
        None,
        Some(&json!({
            "public_id": proj_page.public_id.to_string(),
            "rule_id": rule_uuid.to_string(),
            "database_id": db_row.public_id.to_string(),
        })),
        "프로젝트 자동화 규칙 삭제",
    )
    .await;

    (StatusCode::OK, Json(json!({ "deleted": true }))).into_response()
}

#[derive(Debug, Deserialize)]
pub struct RuleRunsQuery {
    pub rule_id: Option<String>,
    pub limit: Option<i64>,
}

/// `GET /community/api/projects/{id}/rules/runs` — 프로젝트(또는 특정 규칙) 자동화 실행 활동 이력 조회.
pub async fn project_rule_runs_list(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(id_str): AxumPath<String>,
    Query(query): Query<RuleRunsQuery>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.read",
        "GET /api/projects/{id}/rules/runs",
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
    let (_proj_page, db_row) = match resolve_project_for_viewer(pool, &id_str, &session.user).await
    {
        Ok(v) => v,
        Err(r) => return r,
    };

    let rule_filter_uuid = match query.rule_id.as_deref().map(str::trim).filter(|s| !s.is_empty())
    {
        Some(s) => match parse_uuid_str(s) {
            Some(u) => Some(u),
            None => return bad_req("rule_id 형식이 올바르지 않습니다"),
        },
        None => None,
    };
    let limit = query.limit.unwrap_or(50).clamp(1, 100);

    #[derive(FromRow)]
    struct RunRow {
        public_id: Uuid,
        rule_public_id: Uuid,
        rule_name: String,
        task_id: Option<i64>,
        task_public_id: Option<Uuid>,
        task_title: Option<String>,
        actor_username: Option<String>,
        actor_display_name: Option<String>,
        status: String,
        summary: String,
        steps: Value,
        created_at: DateTime<Utc>,
    }

    let rows = if let Some(ru) = rule_filter_uuid {
        sqlx::query_as::<_, RunRow>(
            "SELECT rr.public_id, pr.public_id AS rule_public_id, pr.name AS rule_name, \
                    p.id AS task_id, p.public_id AS task_public_id, p.title AS task_title, \
                    u.username AS actor_username, u.display_name AS actor_display_name, \
                    rr.status, rr.summary, rr.steps, rr.created_at \
               FROM community.project_rule_runs rr \
               JOIN community.project_rules pr ON pr.id = rr.rule_id \
               LEFT JOIN community.pages p ON p.id = rr.task_id AND p.deleted_at IS NULL \
               LEFT JOIN public.users u ON u.id = rr.actor_id \
              WHERE rr.database_id = $1 AND pr.public_id = $2 \
              ORDER BY rr.id DESC \
              LIMIT $3",
        )
        .bind(db_row.id)
        .bind(ru)
        .bind(limit)
        .fetch_all(pool)
        .await
        .unwrap_or_default()
    } else {
        sqlx::query_as::<_, RunRow>(
            "SELECT rr.public_id, pr.public_id AS rule_public_id, pr.name AS rule_name, \
                    p.id AS task_id, p.public_id AS task_public_id, p.title AS task_title, \
                    u.username AS actor_username, u.display_name AS actor_display_name, \
                    rr.status, rr.summary, rr.steps, rr.created_at \
               FROM community.project_rule_runs rr \
               JOIN community.project_rules pr ON pr.id = rr.rule_id \
               LEFT JOIN community.pages p ON p.id = rr.task_id AND p.deleted_at IS NULL \
               LEFT JOIN public.users u ON u.id = rr.actor_id \
              WHERE rr.database_id = $1 \
              ORDER BY rr.id DESC \
              LIMIT $2",
        )
        .bind(db_row.id)
        .bind(limit)
        .fetch_all(pool)
        .await
        .unwrap_or_default()
    };

    let task_ids: Vec<i64> = rows
        .iter()
        .filter_map(|r| r.task_id)
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    let readable_tasks: HashSet<i64> = if task_ids.is_empty() {
        HashSet::new()
    } else {
        community_page_rows_nodoc(pool, &task_ids, &session.user)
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

    let runs: Vec<Value> = rows
        .into_iter()
        .map(|r| {
            let can_see_task = r.task_id.is_some_and(|tid| readable_tasks.contains(&tid));
            json!({
                "id": r.public_id,
                "rule_id": r.rule_public_id,
                "rule_name": r.rule_name,
                "status": r.status,
                "summary": r.summary,
                "steps": r.steps,
                "created_at": r.created_at,
                "actor": r.actor_username.map(|u| json!({
                    "username": u,
                    "display_name": r.actor_display_name.unwrap_or(u),
                })),
                "task": if can_see_task {
                    r.task_public_id.map(|tid| json!({
                        "id": tid,
                        "title": r.task_title.unwrap_or_default(),
                    }))
                } else {
                    None
                },
            })
        })
        .collect();

    (StatusCode::OK, Json(json!({ "runs": runs }))).into_response()
}

// ─────────────────────────────────────────────────────────────────────────────
// 동기 단일 패스 실행 엔진
// ─────────────────────────────────────────────────────────────────────────────

#[derive(FromRow)]
struct ActiveRuleRow {
    id: i64,
    public_id: Uuid,
    database_id: i64,
    name: String,
    trigger: Value,
    actions: Value,
}

async fn load_task_project_db_ids(pool: &PgPool, page: &PageRow) -> Vec<i64> {
    let mut ids = Vec::new();
    let mut seen = HashSet::new();
    if let Some(primary) = page.database_id {
        if seen.insert(primary) {
            ids.push(primary);
        }
    }
    let extra: Vec<i64> = sqlx::query_scalar(
        "SELECT database_id FROM community.task_project_placements WHERE page_id = $1 ORDER BY added_at ASC",
    )
    .bind(page.id)
    .fetch_all(pool)
    .await
    .unwrap_or_default();
    for did in extra {
        if seen.insert(did) {
            ids.push(did);
        }
    }
    ids
}

async fn load_db_row_by_id(pool: &PgPool, db_id: i64) -> Option<DbRow> {
    let db_uuid: Option<Uuid> =
        sqlx::query_scalar("SELECT public_id FROM community.databases WHERE id = $1")
            .bind(db_id)
            .fetch_optional(pool)
            .await
            .ok()
            .flatten();
    let uid = db_uuid?;
    community_db_row(pool, uid).await.ok().flatten()
}

/// 작업 상태/섹션/추가 이벤트 발생 시 일치하는 프로젝트 규칙을 **단일 패스(비재귀)**로 실행한다.
/// 실제 변경이 발생한 규칙 요약 목록(`Vec<Value>`)을 반환해 API 응답의 `triggered_rules`로 전달한다.
pub async fn run_matching_project_rules(
    pool: &PgPool,
    task_uuid: Uuid,
    actor: &UserRow,
    perms: &[PermissionSpec],
    event: RuleEvent<'_>,
) -> Vec<Value> {
    let Ok(Some(initial_task)) = community_page_row_nodoc(pool, task_uuid, actor).await else {
        return Vec::new();
    };
    if !community_authz::decide_page_change(actor, &initial_task).0 {
        return Vec::new();
    }

    let target_db_ids: Vec<i64> = match &event {
        RuleEvent::StatusChanged { .. } => load_task_project_db_ids(pool, &initial_task).await,
        RuleEvent::SectionChanged { database_id, .. } | RuleEvent::TaskAdded { database_id, .. } => {
            vec![*database_id]
        }
    };
    if target_db_ids.is_empty() {
        return Vec::new();
    }

    let rules = sqlx::query_as::<_, ActiveRuleRow>(
        "SELECT id, public_id, database_id, name, trigger, actions \
           FROM community.project_rules \
          WHERE database_id = ANY($1) AND is_enabled = true AND deleted_at IS NULL \
          ORDER BY id ASC",
    )
    .bind(&target_db_ids)
    .fetch_all(pool)
    .await
    .unwrap_or_default();

    let mut triggered = Vec::new();
    for rule in rules {
        if !evaluate_rule_trigger(&rule.trigger, &event) {
            continue;
        }
        if let Some(summary_val) = execute_single_rule(pool, &rule, task_uuid, actor, perms).await {
            triggered.push(summary_val);
        }
    }
    triggered
}

async fn execute_single_rule(
    pool: &PgPool,
    rule: &ActiveRuleRow,
    task_uuid: Uuid,
    actor: &UserRow,
    perms: &[PermissionSpec],
) -> Option<Value> {
    let db_row = load_db_row_by_id(pool, rule.database_id).await?;
    let proj_page = community_page_row_by_id(pool, db_row.page_id, actor, false, false, false)
        .await
        .ok()
        .flatten()?;
    let section_opts = section_options_of(&db_row);
    let actions = rule.actions.as_array()?;

    let mut steps_log: Vec<Value> = Vec::with_capacity(actions.len());
    let mut ok_summaries: Vec<String> = Vec::new();
    let mut skipped_summaries: Vec<String> = Vec::new();
    let mut blocked_count: usize = 0;

    for action in actions {
        let Some(task) = community_page_row_nodoc(pool, task_uuid, actor).await.ok().flatten() else {
            break;
        };
        let Some(atype) = action.get("type").and_then(Value::as_str) else {
            continue;
        };
        match atype {
            "move_section" => {
                let sec = action.get("section").and_then(Value::as_str).unwrap_or("").trim();
                if !sec.is_empty() && !section_opts.iter().any(|o| o == sec) {
                    blocked_count += 1;
                    let note = format!("'{}' 섹션이 삭제되어 이동을 건너뛰었습니다", sec);
                    skipped_summaries.push(note.clone());
                    steps_log.push(json!({ "type": "move_section", "outcome": "skipped", "reason": "missing_section", "detail": note }));
                    continue;
                }
                let next_sec_opt = if sec.is_empty() { None } else { Some(sec.to_string()) };
                if task.database_id == Some(db_row.id) {
                    let mut props = task
                        .properties
                        .as_ref()
                        .and_then(Value::as_object)
                        .cloned()
                        .unwrap_or_default();
                    let cur_sec = props
                        .get(SECTION_KEY)
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string);
                    if cur_sec == next_sec_opt {
                        steps_log.push(json!({ "type": "move_section", "outcome": "noop", "section": sec }));
                        continue;
                    }
                    if let Some(ref sv) = next_sec_opt {
                        props.insert(SECTION_KEY.to_string(), Value::String(sv.clone()));
                    } else {
                        props.remove(SECTION_KEY);
                    }
                    if sqlx::query("UPDATE community.pages SET properties = $1 WHERE id = $2")
                        .bind(Value::Object(props))
                        .bind(task.id)
                        .execute(pool)
                        .await
                        .is_ok()
                    {
                        let _ = community_insert_property_event(
                            pool,
                            task.id,
                            "db:section",
                            cur_sec.as_deref(),
                            next_sec_opt.as_deref(),
                            actor.id,
                        )
                        .await;
                        let note = format!("'{}' 섹션으로 이동", section_label_or_none(sec));
                        ok_summaries.push(note.clone());
                        steps_log.push(json!({ "type": "move_section", "outcome": "applied", "section": sec, "detail": note }));
                    } else {
                        blocked_count += 1;
                        steps_log.push(json!({ "type": "move_section", "outcome": "failed" }));
                    }
                } else {
                    let cur_mh: Option<String> = sqlx::query_scalar(
                        "SELECT section_value FROM community.task_project_placements WHERE page_id = $1 AND database_id = $2",
                    )
                    .bind(task.id)
                    .bind(db_row.id)
                    .fetch_optional(pool)
                    .await
                    .ok()
                    .flatten()
                    .flatten();
                    if cur_mh.as_deref().map(str::trim).filter(|s| !s.is_empty())
                        == next_sec_opt.as_deref()
                    {
                        steps_log.push(json!({ "type": "move_section", "outcome": "noop", "section": sec }));
                        continue;
                    }
                    if sqlx::query(
                        "UPDATE community.task_project_placements SET section_value = $3 WHERE page_id = $1 AND database_id = $2",
                    )
                    .bind(task.id)
                    .bind(db_row.id)
                    .bind(&next_sec_opt)
                    .execute(pool)
                    .await
                    .is_ok()
                    {
                        let _ = community_insert_property_event(
                            pool,
                            task.id,
                            "db:section",
                            cur_mh.as_deref(),
                            next_sec_opt.as_deref(),
                            actor.id,
                        )
                        .await;
                        let note = format!("'{}' 섹션으로 이동", section_label_or_none(sec));
                        ok_summaries.push(note.clone());
                        steps_log.push(json!({ "type": "move_section", "outcome": "applied", "section": sec, "detail": note }));
                    } else {
                        blocked_count += 1;
                        steps_log.push(json!({ "type": "move_section", "outcome": "failed" }));
                    }
                }
            }
            "set_status" => {
                let want = action.get("status").and_then(Value::as_str).unwrap_or("");
                if task.status.as_deref() == Some(want) {
                    steps_log.push(json!({ "type": "set_status", "outcome": "noop", "status": want }));
                    continue;
                }
                let completed_at_next = if want == "done" { Some(Utc::now()) } else { None };
                if sqlx::query("UPDATE community.pages SET status = $1, completed_at = $2 WHERE id = $3")
                    .bind(want)
                    .bind(completed_at_next)
                    .bind(task.id)
                    .execute(pool)
                    .await
                    .is_ok()
                {
                    let _ = community_insert_property_event(
                        pool,
                        task.id,
                        "status",
                        task.status.as_deref(),
                        Some(want),
                        actor.id,
                    )
                    .await;
                    let note = format!("상태 '{}' 변경", status_ko_label(want));
                    ok_summaries.push(note.clone());
                    steps_log.push(json!({ "type": "set_status", "outcome": "applied", "status": want, "detail": note }));
                } else {
                    blocked_count += 1;
                    steps_log.push(json!({ "type": "set_status", "outcome": "failed" }));
                }
            }
            "set_assignee" => {
                let want_user = action.get("username").and_then(Value::as_str).map(str::trim);
                let auth_actor = to_auth_user_from_row(actor);
                let auth_page = to_auth_page_row(&task);
                if !crate::authz::decide_page_assign(&auth_actor, &auth_page, perms).0 {
                    blocked_count += 1;
                    let note = "담당자 변경 권한이 없어 건너뛰었습니다".to_string();
                    skipped_summaries.push(note.clone());
                    steps_log.push(json!({ "type": "set_assignee", "outcome": "skipped", "reason": "cannot_assign", "detail": note }));
                    continue;
                }
                match want_user {
                    None | Some("") => {
                        if task.assignee_id.is_none() {
                            steps_log.push(json!({ "type": "set_assignee", "outcome": "noop" }));
                            continue;
                        }
                        if sqlx::query("UPDATE community.pages SET assignee_id = NULL WHERE id = $1")
                            .bind(task.id)
                            .execute(pool)
                            .await
                            .is_ok()
                        {
                            let _ = community_insert_property_event(
                                pool,
                                task.id,
                                "assignee",
                                task.assignee_username.as_deref(),
                                None,
                                actor.id,
                            )
                            .await;
                            let note = "담당자 지정 해제".to_string();
                            ok_summaries.push(note.clone());
                            steps_log.push(json!({ "type": "set_assignee", "outcome": "applied", "detail": note }));
                        }
                    }
                    Some(uname) => {
                        let Ok(Some(target_u)) = community_user_by_name(pool, uname).await else {
                            blocked_count += 1;
                            let note = format!("사용자 '{}' 를 찾을 수 없어 건너뛰었습니다", uname);
                            skipped_summaries.push(note.clone());
                            steps_log.push(json!({ "type": "set_assignee", "outcome": "skipped", "reason": "user_not_found", "detail": note }));
                            continue;
                        };
                        let Ok(Some(tr)) = community_page_row_nodoc(pool, task_uuid, &target_u).await else {
                            blocked_count += 1;
                            let note = format!("{} 님에게 작업 편집 권한이 없어 건너뛰었습니다", uname);
                            skipped_summaries.push(note.clone());
                            steps_log.push(json!({ "type": "set_assignee", "outcome": "skipped", "reason": "target_denied", "detail": note }));
                            continue;
                        };
                        let ta = to_auth_user_from_row(&target_u);
                        let tp = to_auth_page_row(&tr);
                        if !crate::authz::decide_assign_target(Some(&ta), &tp, perms).0 {
                            blocked_count += 1;
                            let note = format!("{} 님에게 작업 편집 권한이 없어 건너뛰었습니다", uname);
                            skipped_summaries.push(note.clone());
                            steps_log.push(json!({ "type": "set_assignee", "outcome": "skipped", "reason": "target_denied", "detail": note }));
                            continue;
                        }
                        if task.assignee_id == Some(target_u.id) {
                            steps_log.push(json!({ "type": "set_assignee", "outcome": "noop", "username": uname }));
                            continue;
                        }
                        if sqlx::query("UPDATE community.pages SET assignee_id = $1 WHERE id = $2")
                            .bind(target_u.id)
                            .bind(task.id)
                            .execute(pool)
                            .await
                            .is_ok()
                        {
                            let _ = community_insert_property_event(
                                pool,
                                task.id,
                                "assignee",
                                task.assignee_username.as_deref(),
                                Some(target_u.username.as_str()),
                                actor.id,
                            )
                            .await;
                            if target_u.id != actor.id {
                                let _ = community_notify(
                                    pool,
                                    target_u.id,
                                    "assigned",
                                    Some(actor.id),
                                    Some(task.id),
                                    None,
                                    None,
                                    None,
                                )
                                .await;
                            }
                            let note = format!("담당자 {} 님 지정", target_u.username);
                            ok_summaries.push(note.clone());
                            steps_log.push(json!({ "type": "set_assignee", "outcome": "applied", "username": target_u.username, "detail": note }));
                        }
                    }
                }
            }
            "set_due_offset" => {
                let days = action.get("days").and_then(Value::as_i64).unwrap_or(0).clamp(0, 365);
                let seoul_today = (Utc::now() + Duration::hours(9)).date_naive();
                let target_due = seoul_today + Duration::days(days);
                if task.start_date.is_some_and(|sd| sd > target_due) {
                    blocked_count += 1;
                    let note = "시작 예정일이 목표 마감일보다 뒤여서 마감일 설정을 건너뛰었습니다".to_string();
                    skipped_summaries.push(note.clone());
                    steps_log.push(json!({ "type": "set_due_offset", "outcome": "skipped", "reason": "start_after_due", "detail": note }));
                    continue;
                }
                if task.due_date == Some(target_due) {
                    steps_log.push(json!({ "type": "set_due_offset", "outcome": "noop" }));
                    continue;
                }
                if sqlx::query("UPDATE community.pages SET due_date = $1 WHERE id = $2")
                    .bind(target_due)
                    .bind(task.id)
                    .execute(pool)
                    .await
                    .is_ok()
                {
                    let from_s = task.due_date.map(|d| d.to_string());
                    let to_s = target_due.to_string();
                    let _ = community_insert_property_event(
                        pool,
                        task.id,
                        "due",
                        from_s.as_deref(),
                        Some(to_s.as_str()),
                        actor.id,
                    )
                    .await;
                    let note = format!("마감일 {} 설정", to_s);
                    ok_summaries.push(note.clone());
                    steps_log.push(json!({ "type": "set_due_offset", "outcome": "applied", "due": to_s, "detail": note }));
                }
            }
            "add_comment" => {
                let body_txt = action.get("body").and_then(Value::as_str).unwrap_or("").trim();
                if body_txt.is_empty() {
                    continue;
                }
                let auth_user = to_auth_user_from_row(actor);
                let auth_page = to_auth_page_row(&task);
                if !crate::authz::decide_comment_create(&auth_user, &auth_page).0 {
                    blocked_count += 1;
                    let note = "댓글 작성 권한이 없어 건너뛰었습니다".to_string();
                    skipped_summaries.push(note.clone());
                    steps_log.push(json!({ "type": "add_comment", "outcome": "skipped", "reason": "cannot_comment", "detail": note }));
                    continue;
                }
                let (tsv_input, _) = moa_core::search_text::index_text(&[body_txt]);
                if sqlx::query(
                    "INSERT INTO community.comments (page_id, parent_comment_id, block_id, quote, author_id, body, search_tsv) \
                     VALUES ($1, NULL, NULL, NULL, $2, $3, to_tsvector('simple', $4))",
                )
                .bind(task.id)
                .bind(actor.id)
                .bind(body_txt)
                .bind(&tsv_input)
                .execute(pool)
                .await
                .is_ok()
                {
                    let note = "자동 댓글 남김".to_string();
                    ok_summaries.push(note.clone());
                    steps_log.push(json!({ "type": "add_comment", "outcome": "applied", "detail": note }));
                }
            }
            _ => {}
        }
    }

    if ok_summaries.is_empty() && blocked_count == 0 {
        return None;
    }

    let run_status = if !ok_summaries.is_empty() && blocked_count == 0 {
        "ok"
    } else if !ok_summaries.is_empty() {
        "partial"
    } else {
        "skipped"
    };

    let mut summary_parts = ok_summaries.clone();
    summary_parts.extend(skipped_summaries);
    let summary_text: String = summary_parts.join(" · ").chars().take(400).collect();
    let steps_json = Value::Array(steps_log);

    let _ = sqlx::query(
        "INSERT INTO community.project_rule_runs \
         (rule_id, database_id, task_id, actor_id, status, summary, steps) \
         VALUES ($1, $2, $3, $4, $5, $6, $7)",
    )
    .bind(rule.id)
    .bind(rule.database_id)
    .bind(initial_task_id_lookup(pool, task_uuid).await)
    .bind(actor.id)
    .bind(run_status)
    .bind(&summary_text)
    .bind(&steps_json)
    .execute(pool)
    .await;

    if run_status == "ok" || run_status == "partial" {
        Some(json!({
            "rule_id": rule.public_id,
            "rule_name": rule.name,
            "project_id": proj_page.public_id,
            "database_id": db_row.public_id,
            "status": run_status,
            "summary": summary_text,
        }))
    } else {
        None
    }
}

async fn initial_task_id_lookup(pool: &PgPool, task_uuid: Uuid) -> Option<i64> {
    sqlx::query_scalar("SELECT id FROM community.pages WHERE public_id = $1 AND deleted_at IS NULL")
        .bind(task_uuid)
        .fetch_optional(pool)
        .await
        .ok()
        .flatten()
}

// ─── Unit Tests ──────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_trigger_accepts_known_and_rejects_unknown_keys() {
        assert!(validate_trigger(&json!({ "type": "completion_changed", "to": "done" })).is_ok());
        assert!(validate_trigger(&json!({ "type": "completion_changed", "to": "incomplete" })).is_ok());
        assert!(validate_trigger(&json!({ "type": "completion_changed", "to": "bad" })).is_err());
        assert!(validate_trigger(&json!({ "type": "completion_changed", "to": "done", "extra": 1 })).is_err());
        assert!(validate_trigger(&json!({ "type": "status_changed", "to": "review" })).is_ok());
        assert!(validate_trigger(&json!({ "type": "section_changed", "section": "업무(완료 후)" })).is_ok());
        assert!(validate_trigger(&json!({ "type": "task_added", "section": null })).is_ok());
    }

    #[test]
    fn validate_actions_checks_sections_and_limits() {
        let secs = vec!["00. 준비".to_string(), "업무(완료 후)".to_string()];
        assert!(validate_actions(&json!([{ "type": "move_section", "section": "업무(완료 후)" }]), &secs).is_ok());
        assert!(validate_actions(&json!([{ "type": "move_section", "section": "" }]), &secs).is_ok());
        assert!(validate_actions(&json!([{ "type": "move_section", "section": "없는섹션" }]), &secs).is_err());
        assert!(validate_actions(&json!([]), &secs).is_err());
        assert!(validate_actions(&json!([
            { "type": "set_status", "status": "done" },
            { "type": "set_due_offset", "days": 3 },
            { "type": "add_comment", "body": "자동 완료 처리됨" }
        ]), &secs).is_ok());
        assert!(validate_actions(&json!([{ "type": "set_due_offset", "days": 999 }]), &secs).is_err());
    }

    #[test]
    fn evaluate_rule_trigger_matches_only_actual_transitions() {
        let comp_done = json!({ "type": "completion_changed", "to": "done" });
        assert!(evaluate_rule_trigger(&comp_done, &RuleEvent::StatusChanged {
            old_status: Some("doing"),
            new_status: Some("done"),
        }));
        assert!(!evaluate_rule_trigger(&comp_done, &RuleEvent::StatusChanged {
            old_status: Some("done"),
            new_status: Some("done"),
        }));
        assert!(!evaluate_rule_trigger(&comp_done, &RuleEvent::StatusChanged {
            old_status: Some("todo"),
            new_status: Some("doing"),
        }));

        let sec_trg = json!({ "type": "section_changed", "section": "업무(완료 후)" });
        assert!(evaluate_rule_trigger(&sec_trg, &RuleEvent::SectionChanged {
            database_id: 1,
            old_section: Some("01. 진행"),
            new_section: Some("업무(완료 후)"),
        }));
        assert!(!evaluate_rule_trigger(&sec_trg, &RuleEvent::SectionChanged {
            database_id: 1,
            old_section: Some("업무(완료 후)"),
            new_section: Some("업무(완료 후)"),
        }));
    }

    #[test]
    fn auto_rule_name_builds_readable_korean_summary() {
        let name = auto_rule_name(
            &json!({ "type": "completion_changed", "to": "done" }),
            &[json!({ "type": "move_section", "section": "업무(완료 후)" })],
        );
        assert_eq!(name, "작업 완료 시 '업무(완료 후)' 섹션으로 이동");
    }
}

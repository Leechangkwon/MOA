use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;

use axum::body::Bytes;
use axum::extract::{Extension, Query, State};
use axum::http::header::RETRY_AFTER;
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use chrono::{DateTime, Duration, Utc};
use moa_core::authz::{can_read_item, can_upload_at_all, PermissionSpec, LEVEL_PRIVATE};
use moa_core::security::{constant_time_eq, sha256_hex};
use moa_db::audit::AuditInput;
use moa_db::models::UserRow;
use serde::Serialize;
use serde_json::{json, Value};
use sqlx::FromRow;
use uuid::Uuid;

use crate::files_handlers::load_user_perms;
use crate::middleware::{
    parse_design_prefs, require_admin_sudo, require_gated_api_session,
    sidebar_collapsed_from_headers, RequestContext,
};
use crate::router::{no_store_html, to_page_user, AppState};
use crate::token_handlers::{has_api_token_header, require_api_token};
use moa_web::assets::asset_url;
use moa_web::html::escape_html;
use moa_web::shell::{render_canonical_shell, ShellOptions};

const POLICY_VERSION: &str = "2026-10-17";
const DAILY_LIMIT: i64 = 1000;
const SERVICE_DAILY_LIMIT: i64 = 10000;

const VALID_EVENTS: [&str; 9] = [
    "cache_reused",
    "checkpoint_reused",
    "request_started",
    "response_received",
    "result_saved",
    "run_completed",
    "run_failed",
    "run_started",
    "validation_completed",
];

const VALID_STAGES: [&str; 6] = [
    "checkpoint",
    "complete",
    "prepare",
    "request",
    "save",
    "validate",
];

const VALID_ERRORS: [&str; 28] = [
    "cancelled",
    "checkpoint_integrity",
    "checkpoint_storage",
    "clock_error",
    "incomplete",
    "invalid_identity",
    "model_required",
    "network_error",
    "none",
    "permission_denied",
    "protocol_error",
    "reauth_required",
    "response_group_scope",
    "response_invalid",
    "response_reference",
    "response_scope",
    "save_failed",
    "save_unconfirmed",
    "signature_error",
    "source_changed",
    "source_numbers_invalid",
    "storage_error",
    "stream_interrupted",
    "stream_timeout",
    "unavailable",
    "unexpected_error",
    "unsupported",
    "usage_limit",
];

const VALID_STATUSES: [&str; 4] = ["running", "success", "failure", "waiting"];
const VALID_CACHE: [&str; 3] = ["none", "verified", "checkpoint"];
const VALID_ATTEMPT_KINDS: [&str; 3] = ["initial", "resume", "replay"];
const VALID_MISSING_FIELDS: [&str; 4] = ["qty", "supply", "tax", "tot"];

const DIAGNOSTIC_EVENT_FIELDS: [&str; 20] = [
    "event_id",
    "installation_id",
    "run_id",
    "attempt_id",
    "event",
    "stage",
    "error_code",
    "status",
    "cache",
    "version",
    "code_id",
    "at",
    "elapsed_ms",
    "attempt_index",
    "packet_index",
    "retry_count",
    "item_count",
    "request_id",
    "missing_fields",
    "attempt_kind",
];

fn json_err(status: StatusCode, msg: &'static str) -> Response {
    (status, Json(json!({ "error": msg }))).into_response()
}

#[derive(Debug, Clone, FromRow)]
struct ProgramReleaseRow {
    version: Option<String>,
    sha256: String,
    size_bytes: i64,
    description: String,
    access_level: String,
    team_id: Option<i64>,
    uploaded_by: i64,
    published_at: Option<DateTime<Utc>>,
}

fn can_read_program_row(
    user: &UserRow,
    perms: &[PermissionSpec],
    row: &ProgramReleaseRow,
) -> bool {
    if row.access_level == LEVEL_PRIVATE {
        false
    } else {
        can_read_item(
            &user.role,
            user.id,
            user.team_id,
            perms,
            &row.access_level,
            row.team_id,
            row.uploaded_by,
        )
    }
}

pub async fn get_client_release(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let user = if has_api_token_header(&headers) {
        match require_api_token(
            &state,
            &ctx,
            &headers,
            "GET /api/client/release",
            Some("read"),
        )
        .await
        {
            Ok(tok) => tok.user,
            Err(res) => return res,
        }
    } else {
        match require_gated_api_session(&state, &ctx, &headers, "GET /api/client/release", false)
            .await
        {
            Ok(s) => s.user,
            Err(res) => return res,
        }
    };

    let Ok(perms) = load_user_perms(&state, &user.role).await else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    };

    let rows: Vec<ProgramReleaseRow> = match sqlx::query_as(
        "SELECT f.program_version AS version, f.sha256, f.size_bytes, \
                f.description, f.access_level, f.team_id, f.uploaded_by, \
                f.program_published_at AS published_at \
           FROM files f \
          WHERE f.program AND f.program_current AND f.scan_status = 'clean' AND f.deleted_at IS NULL",
    )
    .fetch_all(state.db.pool())
    .await
    {
        Ok(r) => r,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let mut found = None;
    for r in rows {
        if can_read_program_row(&user, &perms, &r) {
            found = Some(r);
            break;
        }
    }

    let release_json = match found {
        None => Value::Null,
        Some(item) => json!({
            "version": item.version,
            "sha256": item.sha256,
            "size_bytes": item.size_bytes,
            "changes": item.description,
            "published_at": item.published_at.map(|d| d.to_rfc3339()),
            "page": "/tbox/programs",
            "update_policy": "user_selected_when_idle",
            "publisher_verified": true,
            "file_scan": "clean",
        }),
    };

    (StatusCode::OK, Json(json!({ "release": release_json }))).into_response()
}

// ─── Client Diagnostics Gate & Policy ────────────────────────────────────────

async fn require_diagnostics_actor(
    state: &AppState,
    ctx: &RequestContext,
    headers: &HeaderMap,
    route_pattern: &str,
    check_csrf: bool,
) -> Result<UserRow, Response> {
    let user = if has_api_token_header(headers) {
        require_api_token(state, ctx, headers, route_pattern, Some("diagnostics.write"))
            .await?
            .user
    } else {
        require_gated_api_session(state, ctx, headers, route_pattern, check_csrf)
            .await?
            .user
    };

    let Ok(perms) = load_user_perms(state, &user.role).await else {
        return Err(json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"));
    };
    if !can_upload_at_all(&user.role, &perms) {
        let detail = json!({ "policy": "client.diagnostics.write", "route": route_pattern });
        let _ = state
            .db
            .insert_audit_log(
                &AuditInput {
                    request_id: ctx.request_id,
                    actor_id: Some(user.id),
                    actor_name: Some(&user.username),
                    actor_role: Some(&user.role),
                    action: "authz.route",
                    target_type: Some("system"),
                    target_id: None,
                    target_name: Some(route_pattern),
                    access_level: None,
                    result: "deny",
                    reason: Some("role_not_permitted"),
                    ip: ctx.client_ip.as_deref(),
                    user_agent: ctx.user_agent.as_deref(),
                    detail: Some(&detail),
                    summary: "권한 없음 차단",
                },
                &state.config.audit_log_file,
            )
            .await;
        return Err(json_err(StatusCode::FORBIDDEN, "권한이 없습니다"));
    }
    Ok(user)
}

#[derive(Debug, Clone, FromRow)]
struct DiagnosticPolicyRow {
    retention_days: i32,
    daily_enabled: bool,
    weekly_enabled: bool,
    daily_hour: i32,
    weekly_weekday: i32,
}

fn policy_json(row: &DiagnosticPolicyRow) -> Value {
    json!({
        "version": POLICY_VERSION,
        "retention_days": row.retention_days,
        "daily_enabled": row.daily_enabled,
        "weekly_enabled": row.weekly_enabled,
        "daily_hour": row.daily_hour,
        "weekly_weekday": row.weekly_weekday,
        "max_batch": 100,
        "daily_limit": DAILY_LIMIT,
        "service_daily_limit": SERVICE_DAILY_LIMIT,
        "scope": "diagnostics.write",
        "purpose": "PC 비서 오류 유형·완료율·재개·처리 시간 개선",
        "excluded": ["업무 원문", "AI 답변", "인증정보", "계정 이름", "사용자 경로"],
        "access": "관리자만 집계 조회 · 본인은 자기 설치 기록 삭제 가능",
    })
}

async fn load_diagnostic_policy(state: &AppState) -> Result<DiagnosticPolicyRow, Response> {
    let row: Option<DiagnosticPolicyRow> = sqlx::query_as(
        "SELECT retention_days, daily_enabled, weekly_enabled, daily_hour, weekly_weekday \
           FROM client_diagnostic_policy WHERE singleton",
    )
    .fetch_optional(state.db.pool())
    .await
    .map_err(|_| json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"))?;

    row.ok_or_else(|| json_err(StatusCode::SERVICE_UNAVAILABLE, "요약 진단 설정을 준비하고 있습니다."))
}

fn parse_diag_uuid(v: &Value) -> Result<Uuid, ()> {
    let s = v.as_str().ok_or(())?;
    if s.len() != 36 {
        return Err(());
    }
    let u = Uuid::parse_str(s).map_err(|_| ())?;
    if !matches!(u.get_version_num(), 4 | 5) {
        return Err(());
    }
    Ok(u)
}

fn valid_diag_version(s: &str) -> bool {
    if s.len() > 32 {
        return false;
    }
    let parts: Vec<&str> = s.split('.').collect();
    if parts.len() != 4 {
        return false;
    }
    parts[0].len() == 4
        && parts[0].starts_with("20")
        && parts[0].bytes().all(|b| b.is_ascii_digit())
        && parts[1].len() == 2
        && parts[1].bytes().all(|b| b.is_ascii_digit())
        && parts[2].len() == 2
        && parts[2].bytes().all(|b| b.is_ascii_digit())
        && !parts[3].is_empty()
        && !parts[3].starts_with('0')
        && parts[3].bytes().all(|b| b.is_ascii_digit())
}

fn valid_hex_64(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

#[derive(Serialize)]
struct CleanDiagnosticEvent {
    event_id: String,
    installation_id: String,
    run_id: String,
    attempt_id: String,
    request_id: Option<String>,
    event: String,
    stage: String,
    error_code: String,
    status: String,
    cache: String,
    attempt_kind: String,
    version: String,
    code_id: String,
    at: i64,
    elapsed_ms: i64,
    attempt_index: i64,
    packet_index: i64,
    retry_count: i64,
    item_count: i64,
    missing_fields: BTreeMap<String, i64>,
}

struct ParsedDiagItem {
    event_id: Uuid,
    installation_id: Uuid,
    run_id: Uuid,
    request_id: Option<Uuid>,
    version: String,
    code_id: String,
    event: String,
    stage: String,
    status: String,
    error_code: String,
    attempt_kind: String,
    elapsed_ms: i64,
    at: i64,
    payload_json: Value,
    payload_sha256: String,
}

fn clean_diagnostic_event(raw: &Value, now_unix: i64) -> Result<ParsedDiagItem, ()> {
    let obj = raw.as_object().ok_or(())?;
    if obj.len() != DIAGNOSTIC_EVENT_FIELDS.len() {
        return Err(());
    }
    for f in DIAGNOSTIC_EVENT_FIELDS {
        if !obj.contains_key(f) {
            return Err(());
        }
    }

    let event_id = parse_diag_uuid(obj.get("event_id").ok_or(())?)?;
    let installation_id = parse_diag_uuid(obj.get("installation_id").ok_or(())?)?;
    let run_id = parse_diag_uuid(obj.get("run_id").ok_or(())?)?;
    let attempt_id = parse_diag_uuid(obj.get("attempt_id").ok_or(())?)?;

    let request_id = match obj.get("request_id").ok_or(())? {
        Value::Null => None,
        v => Some(parse_diag_uuid(v)?),
    };

    let get_enum = |key: &str, allowed: &[&str]| -> Result<String, ()> {
        let s = obj.get(key).and_then(Value::as_str).ok_or(())?;
        if allowed.contains(&s) {
            Ok(s.to_string())
        } else {
            Err(())
        }
    };

    let event = get_enum("event", &VALID_EVENTS)?;
    let stage = get_enum("stage", &VALID_STAGES)?;
    let error_code = get_enum("error_code", &VALID_ERRORS)?;
    let status = get_enum("status", &VALID_STATUSES)?;
    let cache = get_enum("cache", &VALID_CACHE)?;
    let attempt_kind = get_enum("attempt_kind", &VALID_ATTEMPT_KINDS)?;

    let version = obj.get("version").and_then(Value::as_str).ok_or(())?;
    let code_id = obj.get("code_id").and_then(Value::as_str).ok_or(())?;
    if !valid_diag_version(version) || !valid_hex_64(code_id) {
        return Err(());
    }

    let get_int = |key: &str, min: i64, max: i64| -> Result<i64, ()> {
        let v = obj.get(key).ok_or(())?;
        if v.is_f64() && v.as_i64().is_none() {
            return Err(());
        }
        let n = v.as_i64().ok_or(())?;
        if (min..=max).contains(&n) {
            Ok(n)
        } else {
            Err(())
        }
    };

    let at = get_int("at", 0, 253_402_300_799)?;
    let elapsed_ms = get_int("elapsed_ms", 0, 604_800_000)?;
    let attempt_index = get_int("attempt_index", 1, 1_000_000)?;
    let packet_index = get_int("packet_index", 0, 1_000_000)?;
    let retry_count = get_int("retry_count", 0, 1)?;
    let item_count = get_int("item_count", 0, 1_000_000)?;

    if at < now_unix - 14 * 86400 - 300 || at > now_unix + 300 {
        return Err(());
    }

    let missing_obj = obj.get("missing_fields").and_then(Value::as_object).ok_or(())?;
    let mut missing_counts = BTreeMap::new();
    for (k, v) in missing_obj {
        if !VALID_MISSING_FIELDS.contains(&k.as_str()) {
            return Err(());
        }
        let n = v.as_i64().ok_or(())?;
        if !(0..=1_000_000).contains(&n) {
            return Err(());
        }
        missing_counts.insert(k.clone(), n);
    }

    let expected_stage = match event.as_str() {
        "run_started" => Some("prepare"),
        "request_started" | "response_received" => Some("request"),
        "validation_completed" | "cache_reused" | "checkpoint_reused" => Some("validate"),
        "result_saved" => Some("save"),
        "run_completed" => Some("complete"),
        _ => None,
    };
    if let Some(exp) = expected_stage {
        if stage != exp {
            return Err(());
        }
    }

    if (event == "run_failed" && (status != "failure" || error_code == "none"))
        || (event == "run_completed" && (status != "success" || error_code != "none"))
        || ((event == "request_started" || event == "response_received") && request_id.is_none())
    {
        return Err(());
    }

    if (attempt_kind == "initial") != (attempt_index == 1) {
        return Err(());
    }

    let clean = CleanDiagnosticEvent {
        event_id: event_id.to_string().to_lowercase(),
        installation_id: installation_id.to_string().to_lowercase(),
        run_id: run_id.to_string().to_lowercase(),
        attempt_id: attempt_id.to_string().to_lowercase(),
        request_id: request_id.map(|u| u.to_string().to_lowercase()),
        event: event.clone(),
        stage: stage.clone(),
        error_code: error_code.clone(),
        status: status.clone(),
        cache,
        attempt_kind: attempt_kind.clone(),
        version: version.to_string(),
        code_id: code_id.to_string(),
        at,
        elapsed_ms,
        attempt_index,
        packet_index,
        retry_count,
        item_count,
        missing_fields: missing_counts,
    };

    let json_str = serde_json::to_string(&clean).map_err(|_| ())?;
    let payload_sha256 = sha256_hex(json_str.as_bytes());
    let payload_json = serde_json::to_value(&clean).map_err(|_| ())?;

    Ok(ParsedDiagItem {
        event_id,
        installation_id,
        run_id,
        request_id,
        version: version.to_string(),
        code_id: code_id.to_string(),
        event,
        stage,
        status,
        error_code,
        attempt_kind,
        elapsed_ms,
        at,
        payload_json,
        payload_sha256,
    })
}

pub async fn get_client_diagnostics(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let user = match require_diagnostics_actor(
        &state,
        &ctx,
        &headers,
        "GET /api/client/diagnostics",
        false,
    )
    .await
    {
        Ok(u) => u,
        Err(res) => return res,
    };

    let policy = match load_diagnostic_policy(&state).await {
        Ok(p) => p,
        Err(res) => return res,
    };

    let counts: Result<(i64, i64), _> = sqlx::query_as(
        "SELECT count(*)::bigint AS events, count(DISTINCT installation_id)::bigint AS installations \
           FROM client_diagnostic_events WHERE owner_id = $1",
    )
    .bind(user.id)
    .fetch_one(state.db.pool())
    .await;

    let Ok((events, installations)) = counts else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    };

    (
        StatusCode::OK,
        Json(json!({
            "policy": policy_json(&policy),
            "events": events,
            "installations": installations,
        })),
    )
        .into_response()
}

pub async fn post_client_diagnostics(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let user = match require_diagnostics_actor(
        &state,
        &ctx,
        &headers,
        "POST /api/client/diagnostics",
        true,
    )
    .await
    {
        Ok(u) => u,
        Err(res) => return res,
    };

    if body.len() > 131_072 {
        return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다");
    }
    let Ok(Value::Object(obj)) = serde_json::from_slice::<Value>(&body) else {
        return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다");
    };
    if obj.len() != 4
        || !obj.contains_key("ack")
        || !obj.contains_key("events")
        || !obj.contains_key("policy_version")
        || !obj.contains_key("schema")
        || obj.get("schema").and_then(Value::as_i64) != Some(1)
        || obj.get("ack").and_then(Value::as_bool) != Some(true)
        || obj.get("policy_version").and_then(Value::as_str) != Some(POLICY_VERSION)
    {
        return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다");
    }

    let Some(events_raw) = obj.get("events").and_then(Value::as_array) else {
        return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다");
    };
    if events_raw.is_empty() || events_raw.len() > 100 {
        return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다");
    }

    let now_unix = Utc::now().timestamp();
    let mut batch: Vec<ParsedDiagItem> = Vec::with_capacity(events_raw.len());
    let mut seen_ids: HashMap<Uuid, String> = HashMap::new();
    for raw in events_raw {
        let Ok(item) = clean_diagnostic_event(raw, now_unix) else {
            return json_err(
                StatusCode::BAD_REQUEST,
                "허용된 요약 진단 형식과 PC 시간을 확인해 주세요.",
            );
        };
        if let Some(prev_sha) = seen_ids.get(&item.event_id) {
            if !constant_time_eq(prev_sha, &item.payload_sha256) {
                return json_err(
                    StatusCode::BAD_REQUEST,
                    "허용된 요약 진단 형식과 PC 시간을 확인해 주세요.",
                );
            }
            continue;
        }
        seen_ids.insert(item.event_id, item.payload_sha256.clone());
        batch.push(item);
    }

    let mut tx = match state.db.pool().begin().await {
        Ok(t) => t,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    if sqlx::query("SELECT pg_advisory_xact_lock(74626712, $1::int4)")
        .bind(user.id as i32)
        .execute(&mut *tx)
        .await
        .is_err()
        || sqlx::query("SELECT pg_advisory_xact_lock(74626714)")
            .execute(&mut *tx)
            .await
            .is_err()
    {
        let _ = tx.rollback().await;
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    let event_ids: Vec<Uuid> = batch.iter().map(|i| i.event_id).collect();
    let existing: Vec<(Uuid, String)> = match sqlx::query_as(
        "SELECT event_id, payload_sha256 \
           FROM client_diagnostic_events \
          WHERE owner_id = $1 AND event_id = ANY($2)",
    )
    .bind(user.id)
    .bind(&event_ids)
    .fetch_all(&mut *tx)
    .await
    {
        Ok(r) => r,
        Err(_) => {
            let _ = tx.rollback().await;
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
        }
    };

    let mut old_map: HashMap<Uuid, String> = HashMap::with_capacity(existing.len());
    for (eid, sha) in existing {
        old_map.insert(eid, sha);
    }

    for item in &batch {
        if let Some(prev_sha) = old_map.get(&item.event_id) {
            if !constant_time_eq(prev_sha, &item.payload_sha256) {
                let _ = tx.rollback().await;
                return json_err(
                    StatusCode::CONFLICT,
                    "같은 진단 식별자의 내용이 달라 전송하지 않았습니다.",
                );
            }
        }
    }

    let today: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM client_diagnostic_events \
          WHERE owner_id = $1 AND received_at >= date_trunc('day', clock_timestamp())",
    )
    .bind(user.id)
    .fetch_one(&mut *tx)
    .await
    .unwrap_or(0);

    let total: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM client_diagnostic_events \
          WHERE received_at >= date_trunc('day', clock_timestamp())",
    )
    .fetch_one(&mut *tx)
    .await
    .unwrap_or(0);

    let duplicate_count = old_map.len() as i64;
    let new_count = (batch.len() as i64) - duplicate_count;
    if new_count > 0 && (today + new_count > DAILY_LIMIT || total + new_count > SERVICE_DAILY_LIMIT)
    {
        let _ = tx.rollback().await;
        let mut res = json_err(
            StatusCode::TOO_MANY_REQUESTS,
            "오늘의 요약 진단 전송 한도입니다. 업무는 계속 사용할 수 있습니다.",
        );
        res.headers_mut()
            .insert(RETRY_AFTER, HeaderValue::from_static("3600"));
        return res;
    }

    for item in &batch {
        if old_map.contains_key(&item.event_id) {
            continue;
        }
        let ins = sqlx::query(
            "INSERT INTO client_diagnostic_events \
             (owner_id, event_id, installation_id, run_id, request_id, app_version, code_id, \
              event, stage, status, error_code, attempt_kind, elapsed_ms, occurred_at, \
              payload, payload_sha256) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, \
                     to_timestamp($14::double precision), $15, $16)",
        )
        .bind(user.id)
        .bind(item.event_id)
        .bind(item.installation_id)
        .bind(item.run_id)
        .bind(item.request_id)
        .bind(&item.version)
        .bind(&item.code_id)
        .bind(&item.event)
        .bind(&item.stage)
        .bind(&item.status)
        .bind(&item.error_code)
        .bind(&item.attempt_kind)
        .bind(item.elapsed_ms)
        .bind(item.at as f64)
        .bind(&item.payload_json)
        .bind(&item.payload_sha256)
        .execute(&mut *tx)
        .await;
        if ins.is_err() {
            let _ = tx.rollback().await;
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
        }
    }

    if tx.commit().await.is_err() {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    let detail = json!({
        "diag_received": new_count,
        "diag_duplicate": duplicate_count,
    });
    let _ = state
        .db
        .insert_audit_log(
            &AuditInput {
                request_id: ctx.request_id,
                actor_id: Some(user.id),
                actor_name: Some(&user.username),
                actor_role: Some(&user.role),
                action: "client_diagnostics.receive",
                target_type: Some("user"),
                target_id: Some(user.id),
                target_name: Some(&user.username),
                access_level: None,
                result: "allow",
                reason: None,
                ip: ctx.client_ip.as_deref(),
                user_agent: ctx.user_agent.as_deref(),
                detail: Some(&detail),
                summary: "PC 비서 요약 진단 수신",
            },
            &state.config.audit_log_file,
        )
        .await;

    let accepted_ids: Vec<String> = batch
        .iter()
        .map(|i| i.event_id.to_string().to_lowercase())
        .collect();
    (
        StatusCode::CREATED,
        Json(json!({
            "accepted_ids": accepted_ids,
            "stored": new_count,
            "duplicate": duplicate_count,
        })),
    )
        .into_response()
}

pub async fn delete_client_diagnostics(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let user = match require_diagnostics_actor(
        &state,
        &ctx,
        &headers,
        "DELETE /api/client/diagnostics",
        true,
    )
    .await
    {
        Ok(u) => u,
        Err(res) => return res,
    };

    if body.len() > 256 {
        return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다");
    }
    let Ok(Value::Object(obj)) = serde_json::from_slice::<Value>(&body) else {
        return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다");
    };
    if obj.len() != 1 || !obj.contains_key("installation_id") {
        return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다");
    }
    let Some(id_val) = obj.get("installation_id") else {
        return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다");
    };
    let Ok(inst_id) = parse_diag_uuid(id_val) else {
        return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다");
    };

    let deleted = match sqlx::query(
        "DELETE FROM client_diagnostic_events WHERE owner_id = $1 AND installation_id = $2",
    )
    .bind(user.id)
    .bind(inst_id)
    .execute(state.db.pool())
    .await
    {
        Ok(res) => res.rows_affected() as i64,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let detail = json!({ "diag_deleted": deleted });
    let _ = state
        .db
        .insert_audit_log(
            &AuditInput {
                request_id: ctx.request_id,
                actor_id: Some(user.id),
                actor_name: Some(&user.username),
                actor_role: Some(&user.role),
                action: "client_diagnostics.delete",
                target_type: Some("user"),
                target_id: Some(user.id),
                target_name: Some(&user.username),
                access_level: None,
                result: "allow",
                reason: None,
                ip: ctx.client_ip.as_deref(),
                user_agent: ctx.user_agent.as_deref(),
                detail: Some(&detail),
                summary: "PC 비서 요약 진단 삭제",
            },
            &state.config.audit_log_file,
        )
        .await;

    (StatusCode::OK, Json(json!({ "ok": true }))).into_response()
}

// ─── Admin Client Diagnostics ────────────────────────────────────────────────

#[derive(Debug, Clone, FromRow)]
struct RunMetricsRow {
    observed_runs: Option<i64>,
    completed_runs: Option<i64>,
    first_completed_runs: Option<i64>,
    resumed_runs: Option<i64>,
    resumed_completed_runs: Option<i64>,
    censored_runs: Option<i64>,
}

#[derive(Debug, Clone, FromRow)]
struct TotalsRow {
    events: Option<i64>,
    installations: Option<i64>,
    ai_request_attempts: Option<i64>,
    completed_responses: Option<i64>,
    cache_reuses: Option<i64>,
    median_completion_ms: Option<f64>,
}

#[derive(Debug, Clone, FromRow)]
struct FailureGroupRow {
    app_version: String,
    code_id: String,
    stage: String,
    error_code: String,
    failure_events: Option<i64>,
    affected_installations: Option<i64>,
    affected_runs: Option<i64>,
    interrupted_attempts: Option<i64>,
}

#[derive(Debug, Clone, Serialize, FromRow)]
struct RollupRow {
    kind: String,
    period_start: chrono::NaiveDate,
    period_end: chrono::NaiveDate,
    created_at: DateTime<Utc>,
    summary: Value,
}

fn test_target_for_error(code: &str) -> &'static str {
    match code {
        "source_numbers_invalid" => "test_closing_missing_values",
        "checkpoint_storage" | "checkpoint_integrity" | "save_unconfirmed" | "save_failed" => {
            "test_closing_checkpoints + test_closing_safe_resume"
        }
        "clock_error" | "invalid_identity" | "signature_error" => "test_auth_clock",
        "stream_interrupted" | "stream_timeout" | "incomplete" => "test_chatgpt_streaming",
        _ => "test_closing_safe_resume + 원인별 합성 재현 추가",
    }
}

async fn load_diagnostics_summary(
    state: &AppState,
    start: DateTime<Utc>,
    end: DateTime<Utc>,
) -> Result<Value, Response> {
    let metrics: RunMetricsRow = sqlx::query_as(
        "WITH runs AS ( \
            SELECT installation_id, run_id, \
                   bool_or(event = 'run_started') AS observed, \
                   bool_or(event = 'run_completed') AS completed, \
                   bool_or(event = 'run_completed' AND attempt_kind = 'initial') AS first_done, \
                   bool_or(attempt_kind = 'resume') AS resumed, \
                   bool_or(event = 'run_completed' AND attempt_kind = 'resume') AS resume_done \
              FROM client_diagnostic_events \
             WHERE received_at >= $1 AND received_at < $2 \
             GROUP BY installation_id, run_id \
        ) \
        SELECT count(*) FILTER (WHERE observed)::bigint AS observed_runs, \
               count(*) FILTER (WHERE observed AND completed)::bigint AS completed_runs, \
               count(*) FILTER (WHERE observed AND first_done)::bigint AS first_completed_runs, \
               count(*) FILTER (WHERE observed AND resumed)::bigint AS resumed_runs, \
               count(*) FILTER (WHERE observed AND resume_done)::bigint AS resumed_completed_runs, \
               count(*) FILTER (WHERE NOT observed)::bigint AS censored_runs \
          FROM runs",
    )
    .bind(start)
    .bind(end)
    .fetch_one(state.db.pool())
    .await
    .map_err(|_| json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"))?;

    let totals: TotalsRow = sqlx::query_as(
        "SELECT count(*)::bigint AS events, \
                count(DISTINCT installation_id)::bigint AS installations, \
                count(DISTINCT request_id) FILTER (WHERE event = 'request_started')::bigint AS ai_request_attempts, \
                count(DISTINCT request_id) FILTER (WHERE event = 'response_received')::bigint AS completed_responses, \
                count(*) FILTER (WHERE event IN ('cache_reused','checkpoint_reused'))::bigint AS cache_reuses, \
                percentile_cont(0.5) WITHIN GROUP (ORDER BY elapsed_ms) FILTER (WHERE event = 'run_completed') AS median_completion_ms \
           FROM client_diagnostic_events \
          WHERE received_at >= $1 AND received_at < $2",
    )
    .bind(start)
    .bind(end)
    .fetch_one(state.db.pool())
    .await
    .map_err(|_| json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"))?;

    let groups: Vec<FailureGroupRow> = sqlx::query_as(
        "SELECT app_version, code_id, stage, error_code, \
                count(*)::bigint AS failure_events, \
                count(DISTINCT installation_id)::bigint AS affected_installations, \
                count(DISTINCT (installation_id, run_id))::bigint AS affected_runs, \
                count(*) FILTER (WHERE event = 'run_failed')::bigint AS interrupted_attempts \
           FROM client_diagnostic_events \
          WHERE received_at >= $1 AND received_at < $2 AND status = 'failure' \
          GROUP BY app_version, code_id, stage, error_code \
          ORDER BY affected_installations DESC, affected_runs DESC, interrupted_attempts DESC \
          LIMIT 100",
    )
    .bind(start)
    .bind(end)
    .fetch_all(state.db.pool())
    .await
    .map_err(|_| json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"))?;

    let observed_runs = metrics.observed_runs.unwrap_or(0);
    let completed_runs = metrics.completed_runs.unwrap_or(0);
    let first_completed_runs = metrics.first_completed_runs.unwrap_or(0);
    let resumed_runs = metrics.resumed_runs.unwrap_or(0);
    let resumed_completed_runs = metrics.resumed_completed_runs.unwrap_or(0);
    let censored_runs = metrics.censored_runs.unwrap_or(0);

    let first_completion_rate = if observed_runs > 0 {
        Some(first_completed_runs as f64 / observed_runs as f64)
    } else {
        None
    };
    let resume_success_rate = if resumed_runs > 0 {
        Some(resumed_completed_runs as f64 / resumed_runs as f64)
    } else {
        None
    };

    let candidates: Vec<Value> = groups
        .into_iter()
        .map(|g| {
            let target = test_target_for_error(&g.error_code);
            json!({
                "app_version": g.app_version,
                "code_id": g.code_id,
                "stage": g.stage,
                "error_code": g.error_code,
                "failure_events": g.failure_events.unwrap_or(0),
                "affected_installations": g.affected_installations.unwrap_or(0),
                "affected_runs": g.affected_runs.unwrap_or(0),
                "interrupted_attempts": g.interrupted_attempts.unwrap_or(0),
                "reproduction": "관측 기록입니다. 합성 재현·검토 전에는 원인 확정이나 자동 수정으로 취급하지 않습니다.",
                "test_target": target,
            })
        })
        .collect();

    Ok(json!({
        "schema": 1,
        "from": start.to_rfc3339(),
        "to": end.to_rfc3339(),
        "metrics": {
            "observed_runs": observed_runs,
            "completed_runs": completed_runs,
            "first_completed_runs": first_completed_runs,
            "resumed_runs": resumed_runs,
            "resumed_completed_runs": resumed_completed_runs,
            "censored_runs": censored_runs,
            "first_completion_rate": first_completion_rate,
            "resume_success_rate": resume_success_rate,
            "events": totals.events.unwrap_or(0),
            "installations": totals.installations.unwrap_or(0),
            "ai_request_attempts": totals.ai_request_attempts.unwrap_or(0),
            "completed_responses": totals.completed_responses.unwrap_or(0),
            "cache_reuses": totals.cache_reuses.unwrap_or(0),
            "median_completion_ms": totals.median_completion_ms.map(|v| v.trunc() as i64),
        },
        "improvement_candidates": candidates,
        "observed_only": true,
        "unobserved_is_not_success": true,
        "usage_tokens": Value::Null,
        "cost": Value::Null,
    }))
}

fn parse_days_param(q: &HashMap<String, String>) -> Result<i64, Response> {
    let raw = q.get("days").map(String::as_str).unwrap_or("7");
    if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return Err(json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다"));
    }
    let days: i64 = raw
        .parse()
        .map_err(|_| json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다"))?;
    if !(1..=30).contains(&days) {
        return Err(json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다"));
    }
    Ok(days)
}

pub async fn admin_client_diagnostics_page(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let sess = match require_admin_sudo(
        &state,
        &ctx,
        &headers,
        "audit.read",
        "GET /admin/client-diagnostics",
        true,
        Some("%2Ftbox%2Fadmin%2Fclient-diagnostics"),
        Some("audit"),
        false,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };

    let days = match parse_days_param(&q) {
        Ok(d) => d,
        Err(res) => return res,
    };

    let now = Utc::now();
    let start = now - Duration::days(days);
    let summary = match load_diagnostics_summary(&state, start, now).await {
        Ok(s) => s,
        Err(res) => return res,
    };
    let policy = match load_diagnostic_policy(&state).await {
        Ok(p) => p,
        Err(res) => return res,
    };
    let reports: Vec<RollupRow> = sqlx::query_as(
        "SELECT kind, period_start, period_end, created_at, summary \
           FROM client_diagnostic_rollups \
          ORDER BY period_start DESC, kind LIMIT 16",
    )
    .fetch_all(state.db.pool())
    .await
    .unwrap_or_default();

    let metrics = summary.get("metrics").cloned().unwrap_or(Value::Null);
    let get_i = |k: &str| metrics.get(k).and_then(Value::as_i64).unwrap_or(0);
    let fmt_rate = |k: &str| -> String {
        match metrics.get(k).and_then(Value::as_f64) {
            Some(r) => format!("{:.1}%", 100.0 * r),
            None => "관측 없음".to_string(),
        }
    };

    let mut body = String::new();
    let _ = write!(
        body,
        r##"<header class="page-head"><div class="page-head__text"><h1 class="page-head__title">PC 비서 요약 진단</h1><p class="page-head__sub">사용자가 전송을 선택한 요약만 모읍니다. 수신 기록이 없는 PC의 상태는 알 수 없습니다.</p></div></header>
<p><a class="btn btn--quiet" href="/tbox/programs">PC 비서 배포함</a></p>
<section class="card card--pad"><h2>최근 {days}일 관측</h2>
<p>수신일 기준 · 실행 {obs}건 · 완료 {comp}건 · 설치 {inst}개</p>
<p>최초 완료율 {first_rate} · 재개 성공률 {resume_rate}</p>
<p>최초 완료 {first_done}건 · 재개 {resumed}건 중 완료 {resume_done}건 · 캐시 재사용 {cache_reuses}회</p>
<p>AI 요청 시도 {attempts}회 · 답변 수신 완료 {responses}회. 실제 과금·토큰 사용량은 확인하지 않았습니다.</p>
<p class="help">전송된 PC의 자기 보고입니다. 반복 클릭은 같은 실행으로 집계하고 최초·재개·완료 후 재확인을 구분합니다. 원문·AI 답변·인증정보·계정 이름·사용자 경로는 받지 않습니다.</p>
</section>
<section class="card card--pad"><h2>개선 검토 후보</h2>"##,
        obs = get_i("observed_runs"),
        comp = get_i("completed_runs"),
        inst = get_i("installations"),
        first_rate = escape_html(&fmt_rate("first_completion_rate")),
        resume_rate = escape_html(&fmt_rate("resume_success_rate")),
        first_done = get_i("first_completed_runs"),
        resumed = get_i("resumed_runs"),
        resume_done = get_i("resumed_completed_runs"),
        cache_reuses = get_i("cache_reuses"),
        attempts = get_i("ai_request_attempts"),
        responses = get_i("completed_responses"),
    );

    let candidates = summary
        .get("improvement_candidates")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    if candidates.is_empty() {
        body.push_str("<p>이 기간에 전송된 오류 기록이 없습니다. 미전송 PC의 성공을 뜻하지는 않습니다.</p>");
    } else {
        for c in candidates {
            let ver = escape_html(c.get("app_version").and_then(Value::as_str).unwrap_or(""));
            let stage = escape_html(c.get("stage").and_then(Value::as_str).unwrap_or(""));
            let err = escape_html(c.get("error_code").and_then(Value::as_str).unwrap_or(""));
            let aff_inst = c.get("affected_installations").and_then(Value::as_i64).unwrap_or(0);
            let aff_runs = c.get("affected_runs").and_then(Value::as_i64).unwrap_or(0);
            let interrupted = c.get("interrupted_attempts").and_then(Value::as_i64).unwrap_or(0);
            let repro = escape_html(c.get("reproduction").and_then(Value::as_str).unwrap_or(""));
            let target = escape_html(c.get("test_target").and_then(Value::as_str).unwrap_or(""));
            let _ = write!(
                body,
                "<details><summary>{ver} · {stage} · {err} — 설치 {aff_inst}개 / 실행 {aff_runs}건</summary>\
                 <p>중단 시도 {interrupted}회. {repro}</p>\
                 <p>재현 검사 대상: {target}</p></details>"
            );
        }
    }

    body.push_str(
        r##"</section>
<section class="card card--pad"><h2>일별·주간 개선 검토</h2><p>서버는 정해진 시각에 요약과 재현 검사 후보를 정리합니다. 코드 수정·배포·업무 승인은 자동으로 하지 않습니다.</p>"##,
    );
    for r in &reports {
        let kind_label = if r.kind == "day" { "일별" } else { "주간" };
        let _ = write!(
            body,
            "<p>{} · {} ~ {} · 생성 {}</p>",
            kind_label,
            escape_html(&r.period_start.to_string()),
            escape_html(&r.period_end.to_string()),
            escape_html(&r.created_at.to_rfc3339()),
        );
    }

    let csrf = moa_core::security::csrf_token(&sess.session_id, &state.config.app_secret);
    let daily_checked = if policy.daily_enabled { " checked" } else { "" };
    let weekly_checked = if policy.weekly_enabled { " checked" } else { "" };
    let _ = write!(
        body,
        r##"<form id="client-diagnostics-policy" data-base="/tbox" data-csrf="{csrf}">
<p><label><input type="checkbox" name="daily_enabled"{daily_checked}> 일별 요약 만들기</label> <label><input type="checkbox" name="weekly_enabled"{weekly_checked}> 주간 개선 후보 만들기</label></p>
<p><label>요약 생성 시각(한국 시간) <input type="number" name="daily_hour" min="0" max="23" value="{daily_hour}" required>시</label></p>
<p><label>주간 검토 요일 <select name="weekly_weekday">"##,
        csrf = escape_html(&csrf),
        daily_hour = policy.daily_hour,
    );
    for (num, label) in [
        (1, "월"),
        (2, "화"),
        (3, "수"),
        (4, "목"),
        (5, "금"),
        (6, "토"),
        (7, "일"),
    ] {
        let sel = if policy.weekly_weekday == num {
            " selected"
        } else {
            ""
        };
        let _ = write!(body, "<option value=\"{num}\"{sel}>{label}요일</option>");
    }
    let diag_js = asset_url(&state.config.public_assets_dir, "client-diagnostics.js");
    let _ = write!(
        body,
        r##"</select></label></p>
<p><label>진단 보관 기간 <input type="number" name="retention_days" min="1" max="30" value="{ret_days}" required>일</label><span class="help">최대 30일이며 지난 진단은 정기 작업에서 삭제합니다. 업무 자료는 대상이 아닙니다.</span></p>
<button class="btn btn--primary" type="submit">진단 운영 설정 저장</button><p id="client-diagnostics-status" role="status" aria-live="polite"></p>
</form></section>
<script src="{diag_js}" defer></script>"##,
        ret_days = policy.retention_days,
        diag_js = escape_html(&diag_js),
    );

    let prefs = parse_design_prefs(&headers, sess.user.high_contrast);
    let opts = ShellOptions {
        title: "PC 비서 요약 진단",
        active_nav: "programs",
        page_key: "client-diagnostics",
        msg_top: false,
        help_key: None,
        alerts_pwa: false,
        acting: sess.acting,
        real_role: &sess.real_role,
        acting_team_name: None,
        sidebar_collapsed: sidebar_collapsed_from_headers(&headers),
    };
    no_store_html(
        StatusCode::OK,
        render_canonical_shell(
            &state.config.public_assets_dir,
            &state.config.repo_root,
            &prefs,
            &to_page_user(&sess.user),
            &opts,
            &body,
        ),
    )
}

pub async fn get_admin_client_diagnostics(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    if let Err(res) = require_admin_sudo(
        &state,
        &ctx,
        &headers,
        "audit.read",
        "GET /api/admin/client-diagnostics",
        false,
        None,
        None,
        false,
    )
    .await
    {
        return res;
    }

    let days = match parse_days_param(&q) {
        Ok(d) => d,
        Err(res) => return res,
    };
    let now = Utc::now();
    let start = now - Duration::days(days);
    let summary = match load_diagnostics_summary(&state, start, now).await {
        Ok(s) => s,
        Err(res) => return res,
    };
    let policy = match load_diagnostic_policy(&state).await {
        Ok(p) => p,
        Err(res) => return res,
    };
    let reports: Vec<RollupRow> = sqlx::query_as(
        "SELECT kind, period_start, period_end, created_at, summary \
           FROM client_diagnostic_rollups \
          ORDER BY period_start DESC, kind LIMIT 16",
    )
    .fetch_all(state.db.pool())
    .await
    .unwrap_or_default();

    (
        StatusCode::OK,
        Json(json!({
            "summary": summary,
            "policy": policy_json(&policy),
            "reports": reports,
        })),
    )
        .into_response()
}

pub async fn post_admin_client_diagnostics(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let sess = match require_admin_sudo(
        &state,
        &ctx,
        &headers,
        "audit.read",
        "POST /api/admin/client-diagnostics",
        false,
        None,
        None,
        true,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };

    if body.len() > 1024 {
        return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다");
    }
    let Ok(Value::Object(obj)) = serde_json::from_slice::<Value>(&body) else {
        return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다");
    };
    const KEYS: [&str; 5] = [
        "daily_enabled",
        "daily_hour",
        "retention_days",
        "weekly_enabled",
        "weekly_weekday",
    ];
    if obj.len() != KEYS.len() || !KEYS.iter().all(|k| obj.contains_key(*k)) {
        return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다");
    }

    let Some(daily_enabled) = obj.get("daily_enabled").and_then(Value::as_bool) else {
        return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다");
    };
    let Some(weekly_enabled) = obj.get("weekly_enabled").and_then(Value::as_bool) else {
        return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다");
    };
    let get_bounded_i32 = |key: &str, min: i64, max: i64| -> Option<i32> {
        let v = obj.get(key)?;
        if v.is_f64() && v.as_i64().is_none() {
            return None;
        }
        let n = v.as_i64()?;
        (min..=max).contains(&n).then_some(n as i32)
    };
    let Some(daily_hour) = get_bounded_i32("daily_hour", 0, 23) else {
        return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다");
    };
    let Some(weekly_weekday) = get_bounded_i32("weekly_weekday", 1, 7) else {
        return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다");
    };
    let Some(retention_days) = get_bounded_i32("retention_days", 1, 30) else {
        return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다");
    };

    if sqlx::query(
        "UPDATE client_diagnostic_policy \
            SET retention_days = $1, daily_enabled = $2, weekly_enabled = $3, \
                daily_hour = $4, weekly_weekday = $5 \
          WHERE singleton",
    )
    .bind(retention_days)
    .bind(daily_enabled)
    .bind(weekly_enabled)
    .bind(daily_hour)
    .bind(weekly_weekday)
    .execute(state.db.pool())
    .await
    .is_err()
    {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    let detail = json!({ "diag_policy": Value::Object(obj) });
    let _ = state
        .db
        .insert_audit_log(
            &AuditInput {
                request_id: ctx.request_id,
                actor_id: Some(sess.user.id),
                actor_name: Some(&sess.user.username),
                actor_role: Some(&sess.user.role),
                action: "client_diagnostics.policy",
                target_type: Some("system"),
                target_id: None,
                target_name: None,
                access_level: None,
                result: "allow",
                reason: None,
                ip: ctx.client_ip.as_deref(),
                user_agent: ctx.user_agent.as_deref(),
                detail: Some(&detail),
                summary: "PC 비서 요약 진단 운영 설정 변경",
            },
            &state.config.audit_log_file,
        )
        .await;

    (StatusCode::OK, Json(json!({ "ok": true }))).into_response()
}

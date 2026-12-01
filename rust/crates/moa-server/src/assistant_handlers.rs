use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use axum::body::{Body, Bytes};
use axum::extract::{Extension, Path as AxumPath, Query, State};
use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE, RETRY_AFTER};
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use chrono::{DateTime, SecondsFormat, Utc};
use moa_core::authz::{
    can_community_write, can_read_item, next_forced_step, PermissionSpec, LEVEL_PRIVATE,
};
use moa_core::gemini::{gemini_generate, valid_gemini_key};
use moa_core::security::{constant_time_eq, sha256_hex};
use moa_db::audit::AuditInput;
use moa_db::models::UserRow;
use moa_db::p3::{MemberAiTurnRow, ReserveAiTurnOutcome};
use serde_json::{json, Value};
use sqlx::FromRow;
use tokio::io::AsyncWriteExt;
use tokio_util::io::ReaderStream;
use uuid::Uuid;

use crate::files_handlers::load_user_perms;
use crate::middleware::RequestContext;
use crate::router::AppState;
use crate::token_handlers::require_api_token;
use moa_web::assets::load_legal_docs_config;

const AI_MODEL: &str = "gemini-3.6-flash";
const ASSISTANT_TOOLS: [&str; 2] = ["files.search", "files.evidence"];
const FINAL_STATUSES: [&str; 3] = ["succeeded", "failed", "cancelled"];
const MAX_BODY_BYTES: usize = 16_384;

#[derive(Debug)]
struct AssistantError {
    http: StatusCode,
    kind: &'static str,
    message: &'static str,
    retryable: bool,
}

impl AssistantError {
    fn new(http: StatusCode, kind: &'static str, message: &'static str, retryable: bool) -> Self {
        Self {
            http,
            kind,
            message,
            retryable,
        }
    }

    fn invalid() -> Self {
        Self::new(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "요청 형식이나 허용된 작업을 확인하세요.",
            false,
        )
    }

    fn payload(&self, ctx: &RequestContext, run_id: Option<&str>) -> Value {
        let mut obj = serde_json::Map::new();
        obj.insert("code".to_string(), Value::String(self.kind.to_string()));
        obj.insert(
            "message".to_string(),
            Value::String(self.message.to_string()),
        );
        obj.insert("retryable".to_string(), Value::Bool(self.retryable));
        obj.insert(
            "request_id".to_string(),
            Value::String(ctx.request_id.to_string()),
        );
        if let Some(id) = run_id {
            obj.insert("run_id".to_string(), Value::String(id.to_string()));
        }
        Value::Object(obj)
    }

    fn into_chat_response(self) -> Response {
        (
            self.http,
            Json(json!({
                "error": self.message,
                "code": self.kind,
            })),
        )
            .into_response()
    }

    fn into_runs_response(self, ctx: &RequestContext, run_id: Option<&str>) -> Response {
        let mut res = (
            self.http,
            Json(json!({ "error": self.payload(ctx, run_id) })),
        )
            .into_response();
        if self.http == StatusCode::TOO_MANY_REQUESTS {
            res.headers_mut()
                .insert(RETRY_AFTER, HeaderValue::from_static("60"));
        }
        res
    }
}

fn read_env_setting(key: &str) -> Option<String> {
    if let Ok(val) = std::env::var(key) {
        return Some(val);
    }
    let env_path = std::env::var("MOA_ENV_FILE").unwrap_or_else(|_| ".env".to_string());
    let raw = fs::read_to_string(env_path).ok()?;
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let Some((k, v)) = trimmed.split_once('=') else {
            continue;
        };
        if k.trim() != key {
            continue;
        }
        let mut val = v.trim();
        if val.len() >= 2
            && ((val.starts_with('"') && val.ends_with('"'))
                || (val.starts_with('\'') && val.ends_with('\'')))
        {
            val = &val[1..val.len() - 1];
        }
        return Some(val.to_string());
    }
    None
}

fn assistant_enabled() -> bool {
    read_env_setting("ASSISTANT_ENABLED").as_deref() == Some("1")
}

fn test_adapter_available(state: &AppState) -> bool {
    read_env_setting("ASSISTANT_TEST_ADAPTER").as_deref() == Some("1")
        && state.config.db_name.starts_with("tbox_assistant_test_")
}

fn ensure_assistant_enabled() -> Result<(), AssistantError> {
    if assistant_enabled() {
        Ok(())
    } else {
        Err(AssistantError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "service_disabled",
            "비서 실행 서비스가 활성화되지 않았습니다.",
            false,
        ))
    }
}

fn ai_message(reason: &str) -> &'static str {
    match reason {
        "unavailable" => "AI 연결을 준비 중입니다. 관리자가 Gemini 키를 등록하고 사용을 켜면 대화할 수 있어요.",
        "key_invalid" => "Gemini 인증을 확인할 수 없습니다. 관리자에게 API 키와 프로젝트 권한 확인을 요청해 주세요.",
        "key_format" => "API 키 전체를 입력해 주세요. 키 중간에 공백이나 줄바꿈이 들어갈 수 없습니다.",
        "key_missing" => "먼저 Google AI Studio API 키를 입력한 뒤 AI 대화 사용을 켜 주세요.",
        "provider_limit" => "Google 프로젝트의 사용 한도에 도달했습니다. 잠시 뒤 다시 시도해 주세요.",
        "provider_unavailable" => "Gemini가 응답하지 않았습니다. 잠시 뒤 다시 시도해 주세요.",
        "provider_request" => "Gemini가 요청을 받지 못했습니다. 관리자에게 AI 연결 설정 확인을 요청해 주세요.",
        "model_unavailable" => "이 Google 프로젝트에서 Gemini 3.6 Flash를 사용할 수 없습니다. 관리자에게 확인을 요청해 주세요.",
        "blocked" => "이 요청에 대한 답변을 만들지 못했어요. 내용을 바꾸어 질문해 주세요.",
        "interrupted" => "응답을 끝까지 받지 못했습니다. 다시 보내면 새 요청으로 처리됩니다.",
        "user_limit" => "오늘의 AI 사용 횟수를 모두 사용했어요. 내일 다시 이용해 주세요.",
        "site_limit" => "오늘 모아의 공용 AI 사용 횟수를 모두 사용했어요. 관리자에게 문의해 주세요.",
        "busy" => "아직 답변을 작성 중입니다. 잠시 뒤 다시 시도해 주세요.",
        "site_busy" => "다른 대화에 답변 중이에요. 잠시 뒤 다시 보내 주세요.",
        "not_found" => "대화를 찾을 수 없습니다.",
        "request_conflict" => "전송 정보가 바뀌었습니다. 화면을 새로고침한 뒤 다시 보내 주세요.",
        _ => "AI 설정 또는 대화를 저장하지 못했습니다. 관리자에게 문의해 주세요.",
    }
}

fn gemini_key_path(storage_dir: &Path) -> Option<PathBuf> {
    Some(
        storage_dir
            .parent()?
            .join("private-messenger-ai")
            .join("gemini.key"),
    )
}

fn read_gemini_key(storage_dir: &Path) -> Result<String, (&'static str, StatusCode)> {
    let Some(path) = gemini_key_path(storage_dir) else {
        return Err(("storage", StatusCode::SERVICE_UNAVAILABLE));
    };
    let Some(dir) = path.parent() else {
        return Err(("storage", StatusCode::SERVICE_UNAVAILABLE));
    };
    if fs::symlink_metadata(dir).is_ok_and(|m| m.file_type().is_symlink())
        || fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_symlink())
    {
        return Err(("storage", StatusCode::SERVICE_UNAVAILABLE));
    }
    if !path.is_file() {
        return Ok(String::new());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let Ok(meta) = fs::metadata(&path) else {
            return Err(("storage", StatusCode::SERVICE_UNAVAILABLE));
        };
        if (meta.mode() & 0o077) != 0 {
            return Err(("storage", StatusCode::SERVICE_UNAVAILABLE));
        }
    }
    let Ok(raw) = fs::read_to_string(&path) else {
        return Err(("storage", StatusCode::SERVICE_UNAVAILABLE));
    };
    if !valid_gemini_key(&raw) {
        return Err(("key_invalid", StatusCode::SERVICE_UNAVAILABLE));
    }
    Ok(raw)
}

async fn authenticate_assistant_token(
    state: &AppState,
    ctx: &RequestContext,
    headers: &HeaderMap,
    route_pattern: &str,
) -> Result<(UserRow, i64), Response> {
    let tok = require_api_token(state, ctx, headers, route_pattern, Some("assistant.run")).await?;
    let raw_token = headers
        .get("x-api-token")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .unwrap_or("");
    let token_hash = sha256_hex(raw_token.as_bytes());
    let token_id: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM api_tokens WHERE token_hash = $1 AND revoked_at IS NULL",
    )
    .bind(token_hash)
    .fetch_optional(state.db.pool())
    .await
    .map_err(|_| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": "서버 오류" })),
        )
            .into_response()
    })?;
    let Some(tid) = token_id else {
        return Err((
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "API 토큰이 올바르지 않습니다" })),
        )
            .into_response());
    };
    Ok((tok.user, tid))
}

#[derive(Debug, Clone, FromRow)]
struct FreshUserRow {
    role: String,
    team_id: Option<i64>,
    mfa_enabled: bool,
    must_change_password: bool,
    mfa_recovery_required: bool,
}

async fn load_fresh_user_in_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    owner_id: i64,
    token_id: i64,
) -> Result<FreshUserRow, AssistantError> {
    let row: Option<FreshUserRow> = sqlx::query_as(
        "SELECT u.role, u.team_id, u.mfa_enabled, \
                u.must_change_password, u.mfa_recovery_required \
           FROM users u \
           JOIN api_tokens t ON t.user_id = u.id \
          WHERE u.id = $1 AND t.id = $2 AND t.scope = 'assistant.run' \
            AND t.revoked_at IS NULL AND t.expires_at > clock_timestamp() \
            AND u.is_active AND (u.expires_at IS NULL OR u.expires_at >= clock_timestamp()) \
          FOR SHARE OF u, t",
    )
    .bind(owner_id)
    .bind(token_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(|_| {
        AssistantError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "server_error",
            "서버 오류입니다.",
            true,
        )
    })?;

    let Some(u) = row else {
        return Err(AssistantError::new(
            StatusCode::FORBIDDEN,
            "authorization_lost",
            "실행에 사용한 사용자 또는 비서 토큰의 권한이 유효하지 않습니다.",
            false,
        ));
    };

    if next_forced_step(&u.role, u.must_change_password, u.mfa_enabled, u.mfa_recovery_required)
        .is_some()
    {
        return Err(AssistantError::new(
            StatusCode::FORBIDDEN,
            "authorization_lost",
            "실행에 사용한 사용자 또는 비서 토큰의 권한이 유효하지 않습니다.",
            false,
        ));
    }

    Ok(u)
}

async fn load_fresh_user(
    state: &AppState,
    owner_id: i64,
    token_id: i64,
) -> Result<FreshUserRow, AssistantError> {
    let mut tx = state.db.pool().begin().await.map_err(|_| {
        AssistantError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "server_error",
            "서버 오류입니다.",
            true,
        )
    })?;
    let u = load_fresh_user_in_tx(&mut tx, owner_id, token_id).await?;
    let _ = tx.commit().await;
    Ok(u)
}

fn parse_json_object_body(headers: &HeaderMap, body: &Bytes) -> Result<serde_json::Map<String, Value>, AssistantError> {
    let ct = headers
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .trim();
    let ct_base = ct.split(';').next().unwrap_or("").trim();
    if !ct_base.eq_ignore_ascii_case("application/json") {
        return Err(AssistantError::invalid());
    }
    if body.len() > MAX_BODY_BYTES {
        return Err(AssistantError::invalid());
    }
    let Ok(raw) = std::str::from_utf8(body) else {
        return Err(AssistantError::invalid());
    };
    if !raw.trim_start().starts_with('{') {
        return Err(AssistantError::invalid());
    }
    let Ok(Value::Object(map)) = serde_json::from_str::<Value>(raw) else {
        return Err(AssistantError::invalid());
    };
    Ok(map)
}

fn clean_text(val: &Value, min_chars: usize, max_chars: usize) -> Result<String, AssistantError> {
    let Some(s) = val.as_str() else {
        return Err(AssistantError::invalid());
    };
    if s.bytes()
        .any(|b| (b < 0x20 && b != b'\n' && b != b'\r' && b != b'\t') || b == 0x7F)
    {
        return Err(AssistantError::invalid());
    }
    let count = s.chars().count();
    if count < min_chars || count > max_chars {
        return Err(AssistantError::invalid());
    }
    Ok(s.to_string())
}

fn parse_uuid_str(val: Option<&Value>) -> Result<Uuid, AssistantError> {
    let Some(s) = val.and_then(Value::as_str) else {
        return Err(AssistantError::invalid());
    };
    if s.len() != 36 {
        return Err(AssistantError::invalid());
    }
    Uuid::parse_str(s).map_err(|_| AssistantError::invalid())
}

fn parse_uuid_v4_lower(s: &str) -> Result<Uuid, AssistantError> {
    if s.len() != 36 || s.bytes().any(|b| b.is_ascii_uppercase()) {
        return Err(AssistantError::invalid());
    }
    let u = Uuid::parse_str(s).map_err(|_| AssistantError::invalid())?;
    if u.get_version_num() != 4 {
        return Err(AssistantError::invalid());
    }
    Ok(u)
}

fn format_store_date(dt: DateTime<Utc>) -> String {
    dt.to_rfc3339_opts(SecondsFormat::Micros, false)
}

fn public_chat_turn(t: &MemberAiTurnRow) -> Value {
    let expired = t.state == "pending" && (Utc::now() - t.created_at).num_seconds() > 120;
    let state_str = if expired { "failed" } else { t.state.as_str() };
    let err_code = if expired {
        Some("interrupted")
    } else {
        t.error_code.as_deref()
    };
    let effective_err = if state_str == "failed" {
        Some(err_code.unwrap_or("interrupted"))
    } else {
        None
    };
    json!({
        "id": t.id,
        "thread_id": t.thread_id,
        "request_id": t.request_id,
        "prompt": t.prompt,
        "answer": t.answer,
        "state": state_str,
        "created_at": t.created_at.to_rfc3339(),
        "finished_at": t.finished_at.map(|d| d.to_rfc3339()),
        "error": effective_err.map(|c| Value::String(ai_message(c).to_string())).unwrap_or(Value::Null),
        "error_code": effective_err,
    })
}

async fn load_chat_result(
    state: &AppState,
    uid: i64,
    request_id: Uuid,
) -> Result<(StatusCode, Value), Response> {
    let row: Option<MemberAiTurnRow> = sqlx::query_as(
        "SELECT id, thread_id, request_id, prompt, answer, state, error_code, created_at, finished_at \
           FROM member_ai_turns \
          WHERE user_id = $1 AND request_id = $2",
    )
    .bind(uid)
    .bind(request_id)
    .fetch_optional(state.db.pool())
    .await
    .map_err(|_| {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({ "error": ai_message("storage"), "code": "storage" })),
        )
            .into_response()
    })?;

    let Some(turn_row) = row else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": ai_message("not_found"), "code": "not_found" })),
        )
            .into_response());
    };

    let turn = public_chat_turn(&turn_row);
    let status = if turn.get("state").and_then(Value::as_str) == Some("pending") {
        StatusCode::ACCEPTED
    } else {
        StatusCode::OK
    };
    Ok((
        status,
        json!({
            "provider": "gemini",
            "model": AI_MODEL,
            "user_id": uid,
            "turn": turn,
        }),
    ))
}

// ─── /api/assistant/chat ─────────────────────────────────────────────────────

pub async fn get_assistant_chat(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let (user, token_id) =
        match authenticate_assistant_token(&state, &ctx, &headers, "GET /api/assistant/chat").await
        {
            Ok(v) => v,
            Err(res) => return res,
        };
    if let Err(err) = ensure_assistant_enabled() {
        return err.into_chat_response();
    }
    if !can_community_write(&user.role) {
        return (StatusCode::FORBIDDEN, Json(json!({ "error": "권한이 없습니다" }))).into_response();
    }
    for key in q.keys() {
        if key != "request_id" {
            return AssistantError::invalid().into_chat_response();
        }
    }

    if let Some(raw_req) = q.get("request_id") {
        let req_id = match parse_uuid_v4_lower(raw_req) {
            Ok(id) => id,
            Err(err) => return err.into_chat_response(),
        };
        let fresh = match load_fresh_user(&state, user.id, token_id).await {
            Ok(u) => u,
            Err(err) => return err.into_chat_response(),
        };
        if !can_community_write(&fresh.role) {
            return (StatusCode::FORBIDDEN, Json(json!({ "error": "권한이 없습니다" })))
                .into_response();
        }
        return match load_chat_result(&state, user.id, req_id).await {
            Ok((st, payload)) => (st, Json(payload)).into_response(),
            Err(res) => res,
        };
    }

    let Ok(Some(cfg)) = state.db.get_member_ai_settings().await else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({ "error": ai_message("storage"), "code": "storage" })),
        )
            .into_response();
    };
    let Ok(usage) = state.db.member_ai_usage(user.id).await else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({ "error": ai_message("storage"), "code": "storage" })),
        )
            .into_response();
    };
    let key = match read_gemini_key(&state.config.storage_dir) {
        Ok(k) => k,
        Err((code, st)) => {
            return (st, Json(json!({ "error": ai_message(code), "code": code }))).into_response()
        }
    };
    let legal = load_legal_docs_config(&state.config.repo_root);
    let ai_ver = legal
        .versions
        .get("ai_overseas")
        .map(String::as_str)
        .unwrap_or("2026-10-08");
    let consent = matches!(state.db.ai_overseas_agreed(user.id, ai_ver).await, Ok(true));
    let ready = cfg.enabled && !key.is_empty() && consent;

    (
        StatusCode::OK,
        Json(json!({
            "provider": "gemini",
            "model": AI_MODEL,
            "user_id": user.id,
            "ready": ready,
            "consent_required": !consent,
            "consent_url": "/tbox/consent",
            "remaining": (i64::from(cfg.user_daily) - usage.user_used).max(0),
            "user_daily": cfg.user_daily,
            "max_text_chars": 4000,
        })),
    )
        .into_response()
}

pub async fn post_assistant_chat(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
    body: Bytes,
) -> Response {
    let (user, token_id) =
        match authenticate_assistant_token(&state, &ctx, &headers, "POST /api/assistant/chat").await
        {
            Ok(v) => v,
            Err(res) => return res,
        };
    if let Err(err) = ensure_assistant_enabled() {
        return err.into_chat_response();
    }
    if !can_community_write(&user.role) {
        return (StatusCode::FORBIDDEN, Json(json!({ "error": "권한이 없습니다" }))).into_response();
    }
    if !q.is_empty() {
        return AssistantError::invalid().into_chat_response();
    }

    let obj = match parse_json_object_body(&headers, &body) {
        Ok(m) => m,
        Err(err) => return err.into_chat_response(),
    };
    if obj.len() != 3
        || !obj.contains_key("request_id")
        || !obj.contains_key("text")
        || !obj.contains_key("thread_id")
    {
        return AssistantError::invalid().into_chat_response();
    }
    let Some(raw_req_id) = obj.get("request_id").and_then(Value::as_str) else {
        return AssistantError::invalid().into_chat_response();
    };
    let req_uuid = match parse_uuid_v4_lower(raw_req_id) {
        Ok(id) => id,
        Err(err) => return err.into_chat_response(),
    };
    let text_raw = match obj
        .get("text")
        .ok_or_else(AssistantError::invalid)
        .and_then(|v| clean_text(v, 1, 4000))
    {
        Ok(t) => t,
        Err(err) => return err.into_chat_response(),
    };
    let text = text_raw.trim().to_string();
    if text.is_empty() {
        return AssistantError::invalid().into_chat_response();
    }
    let thread_id = match obj.get("thread_id") {
        Some(Value::Null) => None,
        Some(v) => match v.as_i64() {
            Some(tid) if (1..=999_999_999).contains(&tid) => Some(tid),
            _ => return AssistantError::invalid().into_chat_response(),
        },
        None => return AssistantError::invalid().into_chat_response(),
    };

    if state
        .db
        .hit_member_rate_limit("ai-user", &user.id.to_string())
        .await
        .unwrap_or(0)
        > 4
        || state
            .db
            .hit_member_rate_limit("ai-site", "shared")
            .await
            .unwrap_or(0)
            > 12
    {
        let mut res = (
            StatusCode::TOO_MANY_REQUESTS,
            Json(json!({ "error": "요청이 많습니다. 1분 뒤 다시 시도해 주세요." })),
        )
            .into_response();
        res.headers_mut()
            .insert(RETRY_AFTER, HeaderValue::from_static("60"));
        return res;
    }

    let legal = load_legal_docs_config(&state.config.repo_root);
    let ai_ver = legal
        .versions
        .get("ai_overseas")
        .map(String::as_str)
        .unwrap_or("2026-10-08");
    if !matches!(state.db.ai_overseas_agreed(user.id, ai_ver).await, Ok(true)) {
        return (
            StatusCode::CONFLICT,
            Json(json!({
                "error": "AI 기능을 쓰려면 국외 전송 안내에 먼저 동의해 주세요.",
                "code": "ai_consent_required",
            })),
        )
            .into_response();
    }

    let key = match read_gemini_key(&state.config.storage_dir) {
        Ok(k) => k,
        Err((code, st)) => {
            return (st, Json(json!({ "error": ai_message(code), "code": code }))).into_response()
        }
    };

    let turn = match state
        .db
        .reserve_member_ai_turn_tx(user.id, thread_id, &text, req_uuid, !key.is_empty(), AI_MODEL)
        .await
    {
        Ok(ReserveAiTurnOutcome::Existing(_)) => {
            let fresh = match load_fresh_user(&state, user.id, token_id).await {
                Ok(u) => u,
                Err(err) => return err.into_chat_response(),
            };
            if !can_community_write(&fresh.role) {
                return (StatusCode::FORBIDDEN, Json(json!({ "error": "권한이 없습니다" })))
                    .into_response();
            }
            return match load_chat_result(&state, user.id, req_uuid).await {
                Ok((st, payload)) => (st, Json(payload)).into_response(),
                Err(res) => res,
            };
        }
        Ok(ReserveAiTurnOutcome::Conflict) => {
            return (
                StatusCode::CONFLICT,
                Json(json!({ "error": ai_message("request_conflict"), "code": "request_conflict" })),
            )
                .into_response();
        }
        Ok(ReserveAiTurnOutcome::NotFound) => {
            return (
                StatusCode::NOT_FOUND,
                Json(json!({ "error": ai_message("not_found"), "code": "not_found" })),
            )
                .into_response();
        }
        Ok(ReserveAiTurnOutcome::Denied(code, status)) => {
            let st = StatusCode::from_u16(status).unwrap_or(StatusCode::SERVICE_UNAVAILABLE);
            return (st, Json(json!({ "error": ai_message(code), "code": code }))).into_response();
        }
        Ok(ReserveAiTurnOutcome::Reserved(t)) => t,
        Err(_) => {
            return (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({ "error": ai_message("storage"), "code": "storage" })),
            )
                .into_response();
        }
    };

    let hist = state
        .db
        .list_member_ai_turn_context(user.id, turn.thread_id, turn.id)
        .await
        .unwrap_or_default();
    let mut total_chars = text.chars().count();
    let mut contents: Vec<Value> = Vec::new();
    for (p, a) in hist {
        let len = p.chars().count() + a.chars().count();
        if total_chars + len > 16_000 {
            break;
        }
        total_chars += len;
        contents.insert(0, json!({ "role": "model", "parts": [{ "text": a }] }));
        contents.insert(0, json!({ "role": "user", "parts": [{ "text": p }] }));
    }
    contents.push(json!({ "role": "user", "parts": [{ "text": text }] }));

    let payload = json!({
        "systemInstruction": { "parts": [{ "text": "당신은 모아 커뮤니티의 AI 대화 도우미입니다. 기본적으로 한국어로 친근하고 명확하게 답하세요. 사용자가 이 대화에 직접 입력한 내용만 알 수 있습니다. 다른 사용자의 메시지, 사내 파일, 커뮤니티 문서, PC에 접근할 수 없습니다. 웹 검색과 작업 실행 도구도 없습니다. 정보를 조회했거나 작업을 완료했다고 꾸미지 마세요. 최신 사실은 확인이 필요하다고 알려 주세요. 글 다듬기, 정리, 아이디어, 일반 질문을 도와주세요." }] },
        "contents": contents,
        "generationConfig": { "maxOutputTokens": 4096, "thinkingConfig": { "thinkingLevel": "MINIMAL" } }
    });

    match gemini_generate(&key, &payload).await {
        Ok(resp) => {
            let cand = resp.pointer("/candidates/0").cloned().unwrap_or(Value::Null);
            let finish = cand.get("finishReason").and_then(Value::as_str).unwrap_or("");
            if !matches!(finish, "STOP" | "MAX_TOKENS") {
                let _ = state.db.fail_member_ai_turn(turn.id, user.id, "blocked").await;
            } else {
                let mut answer = String::new();
                if let Some(parts) = cand.pointer("/content/parts").and_then(Value::as_array) {
                    for p in parts {
                        if !p.get("thought").and_then(Value::as_bool).unwrap_or(false) {
                            if let Some(t) = p.get("text").and_then(Value::as_str) {
                                answer.push_str(t);
                            }
                        }
                    }
                }
                let mut trimmed = answer.trim().to_string();
                if trimmed.is_empty() {
                    let _ = state.db.fail_member_ai_turn(turn.id, user.id, "blocked").await;
                } else {
                    if trimmed.chars().count() > 19_800 {
                        trimmed = trimmed.chars().take(19_800).collect();
                        trimmed.push_str("\n\n(긴 답변을 줄였어요. 이어서 질문해 주세요.)");
                    } else if finish == "MAX_TOKENS" {
                        trimmed.push_str("\n\n(답변 길이 한도에 도달했어요. 이어서 질문해 주세요.)");
                    }
                    let tok_i32 = |ptr: &str| {
                        resp.pointer(ptr)
                            .and_then(Value::as_i64)
                            .and_then(|v| (0..i64::from(i32::MAX)).contains(&v).then_some(v as i32))
                    };
                    let _ = state
                        .db
                        .complete_member_ai_turn(
                            turn.id,
                            user.id,
                            turn.thread_id,
                            &trimmed,
                            tok_i32("/usageMetadata/promptTokenCount"),
                            tok_i32("/usageMetadata/candidatesTokenCount"),
                            tok_i32("/usageMetadata/totalTokenCount"),
                        )
                        .await;
                }
            }
        }
        Err(fe) => {
            let reason = match fe.http_status {
                Some(400) => "provider_request",
                Some(401 | 403) => "key_invalid",
                Some(404) => "model_unavailable",
                Some(429) => "provider_limit",
                Some(_) => "provider_unavailable",
                None => "interrupted",
            };
            let _ = state.db.fail_member_ai_turn(turn.id, user.id, reason).await;
        }
    }

    let fresh = match load_fresh_user(&state, user.id, token_id).await {
        Ok(u) => u,
        Err(err) => return err.into_chat_response(),
    };
    if !can_community_write(&fresh.role) {
        return (StatusCode::FORBIDDEN, Json(json!({ "error": "권한이 없습니다" }))).into_response();
    }
    match load_chat_result(&state, user.id, req_uuid).await {
        Ok((st, out)) => (st, Json(out)).into_response(),
        Err(res) => res,
    }
}

// ─── /api/assistant/runs ─────────────────────────────────────────────────────

#[derive(Debug, Clone, FromRow)]
struct AssistantRunRow {
    id: Uuid,
    request_hash: String,
    request: Value,
    provider: String,
    status: String,
    phase: String,
    plan: Option<Value>,
    steps: Value,
    result: Option<Value>,
    error: Option<Value>,
    approval_id: Option<Uuid>,
    plan_hash: Option<String>,
    approval_expires_at: Option<DateTime<Utc>>,
    decision: Option<String>,
    event_seq: i32,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    started_at: Option<DateTime<Utc>>,
    finished_at: Option<DateTime<Utc>>,
    approval_expired: bool,
}

#[derive(Debug, Clone, FromRow)]
struct AssistantEventRow {
    seq: i32,
    name: String,
    payload: Value,
    created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, FromRow)]
struct VisibleFileMetaRow {
    public_id: Uuid,
    original_name: String,
    description: String,
    access_level: String,
    team_id: Option<i64>,
    uploaded_by: i64,
    size_bytes: i64,
    created_at: DateTime<Utc>,
    exec_content: bool,
}

async fn can_read_meta_file(
    state: &AppState,
    user: &UserRow,
    perms: &[PermissionSpec],
    row: &VisibleFileMetaRow,
) -> bool {
    if row.access_level == LEVEL_PRIVATE {
        match sqlx::query_scalar::<_, i64>(
            "SELECT 1 FROM files WHERE public_id = $1 AND uploaded_by = $2 \
             UNION ALL \
             SELECT 1 FROM access_grants g JOIN files f ON f.id = g.target_id \
              WHERE g.target_type = 'file' AND f.public_id = $1 AND g.user_id = $2 \
              LIMIT 1",
        )
        .bind(row.public_id)
        .bind(user.id)
        .fetch_optional(state.db.pool())
        .await
        {
            Ok(Some(_)) => true,
            _ => false,
        }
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

async fn find_visible_file_meta(
    state: &AppState,
    user: &UserRow,
    perms: &[PermissionSpec],
    file_id: Uuid,
) -> Result<VisibleFileMetaRow, AssistantError> {
    let row: Option<VisibleFileMetaRow> = sqlx::query_as(
        "SELECT public_id, original_name, description, access_level, team_id, uploaded_by, \
                size_bytes, created_at, exec_content \
           FROM files \
          WHERE public_id = $1 AND deleted_at IS NULL",
    )
    .bind(file_id)
    .fetch_optional(state.db.pool())
    .await
    .map_err(|_| {
        AssistantError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "server_error",
            "서버 오류입니다.",
            true,
        )
    })?;

    let Some(f) = row else {
        return Err(AssistantError::new(
            StatusCode::NOT_FOUND,
            "file_not_found",
            "읽을 수 있는 파일을 찾지 못했습니다.",
            false,
        ));
    };
    if !can_read_meta_file(state, user, perms, &f).await {
        return Err(AssistantError::new(
            StatusCode::NOT_FOUND,
            "file_not_found",
            "읽을 수 있는 파일을 찾지 못했습니다.",
            false,
        ));
    }
    Ok(f)
}

async fn load_visible_files_map(
    state: &AppState,
    user: &UserRow,
    ids: &[Uuid],
) -> HashMap<Uuid, VisibleFileMetaRow> {
    if ids.is_empty() {
        return HashMap::new();
    }
    let Ok(perms) = load_user_perms(state, &user.role).await else {
        return HashMap::new();
    };
    let rows: Vec<VisibleFileMetaRow> = sqlx::query_as(
        "SELECT public_id, original_name, description, access_level, team_id, uploaded_by, \
                size_bytes, created_at, exec_content \
           FROM files \
          WHERE deleted_at IS NULL AND public_id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(state.db.pool())
    .await
    .unwrap_or_default();

    let mut out = HashMap::new();
    for row in rows {
        if can_read_meta_file(state, user, &perms, &row).await {
            out.insert(row.public_id, row);
        }
    }
    out
}

fn public_file_json(row: &VisibleFileMetaRow) -> Value {
    json!({
        "id": row.public_id,
        "name": row.original_name,
        "level": row.access_level,
        "size": row.size_bytes,
        "uploaded_at": format_store_date(row.created_at),
        "exec_content": row.exec_content,
    })
}

fn artifact_from_row(artifact_id: &str, row: &VisibleFileMetaRow) -> Value {
    json!({
        "artifact_id": artifact_id,
        "kind": "file_evidence",
        "file": public_file_json(row),
        "evidence": {
            "kind": "metadata",
            "description": row.description,
            "content_read": false,
        },
        "download_url": format!("/tbox/api/files/{}/download", row.public_id),
    })
}

fn approval_json(r: &AssistantRunRow) -> Value {
    let Some(approval_id) = r.approval_id else {
        return Value::Null;
    };
    json!({
        "approval_id": approval_id,
        "plan_hash": r.plan_hash.as_deref().map(str::trim),
        "expires_at": r.approval_expires_at.map(format_store_date),
        "decision": r.decision,
        "plan": r.plan,
    })
}

fn project_run_view(
    r: &AssistantRunRow,
    files: &HashMap<Uuid, VisibleFileMetaRow>,
) -> Value {
    let mut artifacts = Vec::new();
    let result_val = if FINAL_STATUSES.contains(&r.status.as_str()) {
        if let Some(res_obj) = r.result.as_ref().and_then(Value::as_object) {
            let kind = res_obj
                .get("kind")
                .and_then(Value::as_str)
                .unwrap_or("file_evidence");
            if let Some(refs) = res_obj.get("references").and_then(Value::as_array) {
                for rf in refs {
                    let Some(aid) = rf.get("artifact_id").and_then(Value::as_str) else {
                        continue;
                    };
                    let Some(fid) = rf
                        .get("file_id")
                        .and_then(Value::as_str)
                        .and_then(|s| Uuid::parse_str(s).ok())
                    else {
                        continue;
                    };
                    if let Some(file_row) = files.get(&fid) {
                        artifacts.push(artifact_from_row(aid, file_row));
                    }
                }
            }
            let projected_files: Vec<Value> = artifacts
                .iter()
                .filter_map(|a| a.get("file").cloned())
                .collect();
            json!({
                "kind": kind,
                "files": projected_files,
                "count": artifacts.len(),
                "content_read": false,
            })
        } else {
            Value::Null
        }
    } else {
        Value::Null
    };

    let conv_id = r
        .request
        .get("conversation_id")
        .cloned()
        .unwrap_or(Value::Null);
    let mode = r
        .request
        .get("mode")
        .and_then(Value::as_str)
        .unwrap_or("chat");
    let message = r
        .request
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or("");

    json!({
        "run_id": r.id,
        "conversation_id": conv_id,
        "mode": mode,
        "status": r.status,
        "phase": r.phase,
        "provider": r.provider,
        "inference_available": false,
        "message": message,
        "steps": r.steps,
        "artifacts": artifacts,
        "result": result_val,
        "approval": approval_json(r),
        "error": r.error,
        "last_event_id": r.event_seq,
        "created_at": format_store_date(r.created_at),
        "updated_at": format_store_date(r.updated_at),
        "started_at": r.started_at.map(format_store_date),
        "finished_at": r.finished_at.map(format_store_date),
    })
}

fn collect_ref_file_ids(r: &AssistantRunRow, out: &mut Vec<Uuid>, seen: &mut HashSet<Uuid>) {
    let Some(refs) = r
        .result
        .as_ref()
        .and_then(|v| v.get("references"))
        .and_then(Value::as_array)
    else {
        return;
    };
    for rf in refs {
        if let Some(fid) = rf
            .get("file_id")
            .and_then(Value::as_str)
            .and_then(|s| Uuid::parse_str(s).ok())
        {
            if seen.insert(fid) {
                out.push(fid);
            }
        }
    }
}

fn normalize_run_request(
    map: &serde_json::Map<String, Value>,
) -> Result<(Value, Vec<Uuid>, Option<Uuid>), AssistantError> {
    const ALLOWED: [&str; 7] = [
        "mode",
        "message",
        "conversation_id",
        "attachments",
        "allowed_tools",
        "tool",
        "require_confirmation",
    ];
    for key in map.keys() {
        if !ALLOWED.contains(&key.as_str()) {
            return Err(AssistantError::invalid());
        }
    }

    let mode = match map.get("mode") {
        None => "chat",
        Some(v) => match v.as_str() {
            Some("chat") => "chat",
            Some("tool") => "tool",
            _ => return Err(AssistantError::invalid()),
        },
    };

    let message = match map.get("message") {
        None => {
            if mode == "chat" {
                return Err(AssistantError::invalid());
            }
            String::new()
        }
        Some(v) => clean_text(v, if mode == "chat" { 1 } else { 0 }, 2000)?,
    };
    if mode == "chat" && message.trim().is_empty() {
        return Err(AssistantError::invalid());
    }

    let mut allowed_tools: Vec<String> = match map.get("allowed_tools") {
        None => ASSISTANT_TOOLS.iter().map(|s| (*s).to_string()).collect(),
        Some(Value::Array(arr)) => {
            if arr.is_empty() || arr.len() > 2 {
                return Err(AssistantError::invalid());
            }
            let mut list = Vec::with_capacity(arr.len());
            for item in arr {
                let Some(s) = item.as_str() else {
                    return Err(AssistantError::invalid());
                };
                if !ASSISTANT_TOOLS.contains(&s) || list.iter().any(|x| x == s) {
                    return Err(AssistantError::invalid());
                }
                list.push(s.to_string());
            }
            list
        }
        Some(_) => return Err(AssistantError::invalid()),
    };
    allowed_tools.sort();

    let require_confirmation = match map.get("require_confirmation") {
        None => false,
        Some(Value::Bool(b)) => *b,
        Some(_) => return Err(AssistantError::invalid()),
    };

    let mut attachment_refs: Vec<Uuid> = Vec::new();
    if let Some(raw_att) = map.get("attachments") {
        let Some(arr) = raw_att.as_array() else {
            return Err(AssistantError::invalid());
        };
        if arr.len() > 5 {
            return Err(AssistantError::invalid());
        }
        for item in arr {
            let Some(item_obj) = item.as_object() else {
                return Err(AssistantError::invalid());
            };
            if item_obj.len() != 1 || !item_obj.contains_key("file_id") {
                return Err(AssistantError::invalid());
            }
            let fid = parse_uuid_str(item_obj.get("file_id"))?;
            if attachment_refs.contains(&fid) {
                return Err(AssistantError::invalid());
            }
            attachment_refs.push(fid);
        }
    }
    if !attachment_refs.is_empty() && !allowed_tools.iter().any(|t| t == "files.evidence") {
        return Err(AssistantError::invalid());
    }

    let mut evidence_tool_file: Option<Uuid> = None;
    let tool_val = if mode == "tool" {
        let Some(raw_tool) = map.get("tool").and_then(Value::as_object) else {
            return Err(AssistantError::invalid());
        };
        if raw_tool.len() != 2 || !raw_tool.contains_key("name") || !raw_tool.contains_key("arguments") {
            return Err(AssistantError::invalid());
        }
        let Some(name) = raw_tool.get("name").and_then(Value::as_str) else {
            return Err(AssistantError::invalid());
        };
        if !ASSISTANT_TOOLS.contains(&name) {
            return Err(AssistantError::invalid());
        }
        if !allowed_tools.iter().any(|t| t == name) {
            return Err(AssistantError::new(
                StatusCode::FORBIDDEN,
                "tool_not_permitted",
                "허용된 읽기 도구를 선택하세요.",
                false,
            ));
        }
        let Some(args) = raw_tool.get("arguments").and_then(Value::as_object) else {
            return Err(AssistantError::invalid());
        };
        let norm_args = if name == "files.search" {
            for k in args.keys() {
                if k != "query" && k != "limit" {
                    return Err(AssistantError::invalid());
                }
            }
            let raw_q = args
                .get("query")
                .ok_or_else(AssistantError::invalid)
                .and_then(|v| clean_text(v, 1, 200))?;
            let q = raw_q.trim().to_string();
            if q.is_empty() {
                return Err(AssistantError::invalid());
            }
            let limit = match args.get("limit") {
                None => 20,
                Some(v) => match v.as_i64() {
                    Some(n) if (1..=100).contains(&n) => n,
                    _ => return Err(AssistantError::invalid()),
                },
            };
            json!({ "query": q, "limit": limit })
        } else {
            if args.len() != 1 || !args.contains_key("file_id") {
                return Err(AssistantError::invalid());
            }
            let fid = parse_uuid_str(args.get("file_id"))?;
            evidence_tool_file = Some(fid);
            json!({ "file_id": fid.to_string().to_lowercase() })
        };
        json!({ "name": name, "arguments": norm_args })
    } else {
        if map.contains_key("tool") {
            return Err(AssistantError::invalid());
        }
        Value::Null
    };

    let conversation_id = match map.get("conversation_id") {
        None | Some(Value::Null) => Value::Null,
        Some(v) => Value::String(parse_uuid_str(Some(v))?.to_string().to_lowercase()),
    };

    let attachments_json: Vec<Value> = attachment_refs
        .iter()
        .map(|fid| json!({ "file_id": fid.to_string().to_lowercase() }))
        .collect();

    let normalized = json!({
        "mode": mode,
        "message": message,
        "conversation_id": conversation_id,
        "attachments": attachments_json,
        "allowed_tools": allowed_tools,
        "tool": tool_val,
        "require_confirmation": require_confirmation,
    });
    Ok((normalized, attachment_refs, evidence_tool_file))
}

fn idempotency_key_hash(headers: &HeaderMap) -> Result<String, AssistantError> {
    let Some(raw) = headers.get("idempotency-key").and_then(|v| v.to_str().ok()) else {
        return Err(AssistantError::invalid());
    };
    if raw.is_empty()
        || raw.len() > 128
        || !raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'-'))
    {
        return Err(AssistantError::invalid());
    }
    Ok(sha256_hex(raw.as_bytes()))
}

async fn audit_assistant_deny(
    state: &AppState,
    ctx: &RequestContext,
    user: &UserRow,
    err: &AssistantError,
) {
    let reason = match err.http {
        StatusCode::FORBIDDEN | StatusCode::NOT_FOUND => Some("not_permitted"),
        StatusCode::CONFLICT => Some("invalid_state"),
        StatusCode::TOO_MANY_REQUESTS => Some("quota"),
        _ => None,
    };
    let Some(reason_str) = reason else {
        return;
    };
    let _ = state
        .db
        .insert_audit_log(
            &AuditInput {
                request_id: ctx.request_id,
                actor_id: Some(user.id),
                actor_name: Some(&user.username),
                actor_role: Some(&user.role),
                action: "assistant.request",
                target_type: Some("system"),
                target_id: None,
                target_name: None,
                access_level: None,
                result: "deny",
                reason: Some(reason_str),
                ip: ctx.client_ip.as_deref(),
                user_agent: ctx.user_agent.as_deref(),
                detail: None,
                summary: "비서 실행 요청 거부",
            },
            &state.config.audit_log_file,
        )
        .await;
}

async fn append_run_event_in_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    run_id: Uuid,
    name: &str,
    payload: &Value,
) -> Result<(i32, DateTime<Utc>), AssistantError> {
    let (seq, updated_at): (i32, DateTime<Utc>) = sqlx::query_as(
        "UPDATE assistant_runs SET event_seq = event_seq + 1, updated_at = clock_timestamp() \
          WHERE id = $1 RETURNING event_seq, updated_at",
    )
    .bind(run_id)
    .fetch_one(&mut **tx)
    .await
    .map_err(|_| {
        AssistantError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "server_error",
            "서버 오류입니다.",
            true,
        )
    })?;

    sqlx::query(
        "INSERT INTO assistant_events (run_id, seq, name, payload, created_at) \
         VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(run_id)
    .bind(seq)
    .bind(name)
    .bind(payload)
    .bind(updated_at)
    .execute(&mut **tx)
    .await
    .map_err(|_| {
        AssistantError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "server_error",
            "서버 오류입니다.",
            true,
        )
    })?;

    Ok((seq, updated_at))
}

async fn load_owned_run_in_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    owner_id: i64,
    run_id: Uuid,
    lock: bool,
) -> Result<AssistantRunRow, AssistantError> {
    let sql = if lock {
        "SELECT id, request_hash, request, provider, status, phase, \
                plan, steps, result, error, approval_id, plan_hash, approval_expires_at, decision, \
                event_seq, created_at, updated_at, started_at, finished_at, \
                (approval_expires_at IS NOT NULL AND approval_expires_at <= clock_timestamp()) AS approval_expired \
           FROM assistant_runs WHERE id = $1 AND user_id = $2 FOR UPDATE"
    } else {
        "SELECT id, request_hash, request, provider, status, phase, \
                plan, steps, result, error, approval_id, plan_hash, approval_expires_at, decision, \
                event_seq, created_at, updated_at, started_at, finished_at, \
                (approval_expires_at IS NOT NULL AND approval_expires_at <= clock_timestamp()) AS approval_expired \
           FROM assistant_runs WHERE id = $1 AND user_id = $2"
    };
    let row: Option<AssistantRunRow> = sqlx::query_as(sql)
        .bind(run_id)
        .bind(owner_id)
        .fetch_optional(&mut **tx)
        .await
        .map_err(|_| {
            AssistantError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "server_error",
                "서버 오류입니다.",
                true,
            )
        })?;
    row.ok_or_else(|| {
        AssistantError::new(
            StatusCode::NOT_FOUND,
            "run_not_found",
            "실행을 찾을 수 없습니다.",
            false,
        )
    })
}

async fn load_owned_run(
    state: &AppState,
    owner_id: i64,
    run_id: Uuid,
) -> Result<AssistantRunRow, AssistantError> {
    let row: Option<AssistantRunRow> = sqlx::query_as(
        "SELECT id, request_hash, request, provider, status, phase, \
                plan, steps, result, error, approval_id, plan_hash, approval_expires_at, decision, \
                event_seq, created_at, updated_at, started_at, finished_at, \
                (approval_expires_at IS NOT NULL AND approval_expires_at <= clock_timestamp()) AS approval_expired \
           FROM assistant_runs WHERE id = $1 AND user_id = $2",
    )
    .bind(run_id)
    .bind(owner_id)
    .fetch_optional(state.db.pool())
    .await
    .map_err(|_| {
        AssistantError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "server_error",
            "서버 오류입니다.",
            true,
        )
    })?;
    row.ok_or_else(|| {
        AssistantError::new(
            StatusCode::NOT_FOUND,
            "run_not_found",
            "실행을 찾을 수 없습니다.",
            false,
        )
    })
}

fn run_receipt(r: &AssistantRunRow, replay: bool) -> Value {
    json!({
        "run_id": r.id,
        "status": r.status,
        "events_url": format!("/tbox/api/assistant/runs/{}/events", r.id),
        "created_at": format_store_date(r.created_at),
        "provider": r.provider,
        "inference_available": false,
        "idempotent_replay": replay,
    })
}

pub async fn post_assistant_runs(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let (user, token_id) =
        match authenticate_assistant_token(&state, &ctx, &headers, "POST /api/assistant/runs").await
        {
            Ok(v) => v,
            Err(res) => return res,
        };

    let res = post_assistant_runs_inner(&state, &ctx, &headers, &body, &user, token_id).await;
    match res {
        Ok(val) => (StatusCode::ACCEPTED, Json(val)).into_response(),
        Err(err) => {
            audit_assistant_deny(&state, &ctx, &user, &err).await;
            err.into_runs_response(&ctx, None)
        }
    }
}

async fn post_assistant_runs_inner(
    state: &AppState,
    ctx: &RequestContext,
    headers: &HeaderMap,
    body: &Bytes,
    user: &UserRow,
    token_id: i64,
) -> Result<Value, AssistantError> {
    ensure_assistant_enabled()?;
    let map = parse_json_object_body(headers, body)?;
    let (normalized, attachment_refs, evidence_tool_file) = normalize_run_request(&map)?;
    let key_hash = idempotency_key_hash(headers)?;
    let normalized_json = serde_json::to_string(&normalized).map_err(|_| {
        AssistantError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "server_error",
            "서버 오류입니다.",
            true,
        )
    })?;
    let body_hash = sha256_hex(normalized_json.as_bytes());

    let mode = normalized
        .get("mode")
        .and_then(Value::as_str)
        .unwrap_or("chat");

    let mut tx = state.db.pool().begin().await.map_err(|_| {
        AssistantError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "server_error",
            "서버 오류입니다.",
            true,
        )
    })?;

    let _ = sqlx::query_scalar::<_, i64>("SELECT id FROM users WHERE id = $1 FOR UPDATE")
        .bind(user.id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|_| {
            AssistantError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "server_error",
                "서버 오류입니다.",
                true,
            )
        })?;

    let existing: Option<AssistantRunRow> = sqlx::query_as(
        "SELECT id, request_hash, request, provider, status, phase, \
                plan, steps, result, error, approval_id, plan_hash, approval_expires_at, decision, \
                event_seq, created_at, updated_at, started_at, finished_at, \
                (approval_expires_at IS NOT NULL AND approval_expires_at <= clock_timestamp()) AS approval_expired \
           FROM assistant_runs WHERE user_id = $1 AND idempotency_hash = $2",
    )
    .bind(user.id)
    .bind(&key_hash)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|_| {
        AssistantError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "server_error",
            "서버 오류입니다.",
            true,
        )
    })?;

    if let Some(found) = existing {
        if !constant_time_eq(found.request_hash.trim(), &body_hash) {
            return Err(AssistantError::new(
                StatusCode::CONFLICT,
                "idempotency_conflict",
                "같은 멱등 키에 다른 요청을 보낼 수 없습니다.",
                false,
            ));
        }
        let _ = tx.commit().await;
        return Ok(run_receipt(&found, true));
    }

    let _fresh = load_fresh_user_in_tx(&mut tx, user.id, token_id).await?;
    let provider = if mode == "tool" {
        "native"
    } else if test_adapter_available(state) {
        "test"
    } else {
        return Err(AssistantError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "provider_unavailable",
            "AI 공급자가 연결되지 않았습니다. 파일 검색·근거 조회를 명시적으로 실행하세요.",
            false,
        ));
    };

    if !attachment_refs.is_empty() || evidence_tool_file.is_some() {
        let perms = load_user_perms(state, &user.role).await.map_err(|_| {
            AssistantError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "server_error",
                "서버 오류입니다.",
                true,
            )
        })?;
        for fid in &attachment_refs {
            let _ = find_visible_file_meta(state, user, &perms, *fid).await?;
        }
        if let Some(fid) = evidence_tool_file {
            let _ = find_visible_file_meta(state, user, &perms, fid).await?;
        }
    }

    let (active, recent): (i64, i64) = sqlx::query_as(
        "SELECT count(*) FILTER (WHERE status NOT IN ('succeeded','failed','cancelled')) AS active, \
                count(*) FILTER (WHERE created_at > clock_timestamp() - interval '1 minute') AS recent \
           FROM assistant_runs WHERE user_id = $1",
    )
    .bind(user.id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|_| {
        AssistantError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "server_error",
            "서버 오류입니다.",
            true,
        )
    })?;

    if active >= 10 || recent >= 30 {
        return Err(AssistantError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "rate_limited",
            "진행 중 작업 또는 최근 요청 한도를 넘었습니다.",
            true,
        ));
    }

    let new_id = Uuid::new_v4();
    let mut created: AssistantRunRow = sqlx::query_as(
        "INSERT INTO assistant_runs (id, user_id, token_id, idempotency_hash, request_hash, request, provider) \
         VALUES ($1, $2, $3, $4, $5, $6, $7) \
         RETURNING id, request_hash, request, provider, status, phase, \
                   plan, steps, result, error, approval_id, plan_hash, approval_expires_at, decision, \
                   event_seq, created_at, updated_at, started_at, finished_at, false AS approval_expired",
    )
    .bind(new_id)
    .bind(user.id)
    .bind(token_id)
    .bind(&key_hash)
    .bind(&body_hash)
    .bind(&normalized)
    .bind(provider)
    .fetch_one(&mut *tx)
    .await
    .map_err(|_| {
        AssistantError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "server_error",
            "서버 오류입니다.",
            true,
        )
    })?;

    let (seq, updated_at) =
        append_run_event_in_tx(&mut tx, created.id, "run.created", &json!({ "status": "queued" }))
            .await?;
    created.event_seq = seq;
    created.updated_at = updated_at;

    tx.commit().await.map_err(|_| {
        AssistantError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "server_error",
            "서버 오류입니다.",
            true,
        )
    })?;

    let detail = json!({
        "run_id": created.id,
        "run_status": created.status,
    });
    let _ = state
        .db
        .insert_audit_log(
            &AuditInput {
                request_id: ctx.request_id,
                actor_id: Some(user.id),
                actor_name: Some(&user.username),
                actor_role: Some(&user.role),
                action: "assistant.create",
                target_type: Some("system"),
                target_id: None,
                target_name: None,
                access_level: None,
                result: "allow",
                reason: None,
                ip: ctx.client_ip.as_deref(),
                user_agent: ctx.user_agent.as_deref(),
                detail: Some(&detail),
                summary: "비서 실행 생성",
            },
            &state.config.audit_log_file,
        )
        .await;

    Ok(run_receipt(&created, false))
}

fn parse_runs_cursor(raw: &str) -> Result<(DateTime<Utc>, Uuid), AssistantError> {
    if raw.len() > 256
        || !raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return Err(AssistantError::invalid());
    }
    let decoded = URL_SAFE_NO_PAD
        .decode(raw.as_bytes())
        .map_err(|_| AssistantError::invalid())?;
    let parsed: Vec<Value> =
        serde_json::from_slice(&decoded).map_err(|_| AssistantError::invalid())?;
    if parsed.len() != 2 {
        return Err(AssistantError::invalid());
    }
    let ts_str = parsed[0].as_str().ok_or_else(AssistantError::invalid)?;
    let id_str = parsed[1].as_str().ok_or_else(AssistantError::invalid)?;
    if ts_str.len() < 26
        || !ts_str.contains('.')
        || !(ts_str.ends_with('Z') || ts_str.contains('+') || ts_str.rfind('-').is_some_and(|i| i > 10))
    {
        return Err(AssistantError::invalid());
    }
    let dt = DateTime::parse_from_rfc3339(ts_str)
        .map_err(|_| AssistantError::invalid())?
        .with_timezone(&Utc);
    let uid = Uuid::parse_str(id_str).map_err(|_| AssistantError::invalid())?;
    Ok((dt, uid))
}

pub async fn get_assistant_runs(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let (user, _) =
        match authenticate_assistant_token(&state, &ctx, &headers, "GET /api/assistant/runs").await
        {
            Ok(v) => v,
            Err(res) => return res,
        };

    match get_assistant_runs_inner(&state, &q, &user).await {
        Ok(val) => (StatusCode::OK, Json(val)).into_response(),
        Err(err) => {
            audit_assistant_deny(&state, &ctx, &user, &err).await;
            err.into_runs_response(&ctx, None)
        }
    }
}

async fn get_assistant_runs_inner(
    state: &AppState,
    q: &HashMap<String, String>,
    user: &UserRow,
) -> Result<Value, AssistantError> {
    ensure_assistant_enabled()?;
    for k in q.keys() {
        if k != "limit" && k != "cursor" {
            return Err(AssistantError::invalid());
        }
    }

    let limit: i64 = match q.get("limit") {
        None => 20,
        Some(raw) => {
            if raw.is_empty() || raw.len() > 3 || !raw.bytes().all(|b| b.is_ascii_digit()) {
                return Err(AssistantError::invalid());
            }
            let n: i64 = raw.parse().map_err(|_| AssistantError::invalid())?;
            if !(1..=100).contains(&n) {
                return Err(AssistantError::invalid());
            }
            n
        }
    };

    let cursor = match q.get("cursor") {
        None => None,
        Some(raw) => Some(parse_runs_cursor(raw)?),
    };

    let mut rows: Vec<AssistantRunRow> = if let Some((c_at, c_id)) = cursor {
        sqlx::query_as(
            "SELECT id, request_hash, request, provider, status, phase, \
                    plan, steps, result, error, approval_id, plan_hash, approval_expires_at, decision, \
                    event_seq, created_at, updated_at, started_at, finished_at, \
                    (approval_expires_at IS NOT NULL AND approval_expires_at <= clock_timestamp()) AS approval_expired \
               FROM assistant_runs \
              WHERE user_id = $1 AND (created_at, id) < ($2, $3) \
              ORDER BY created_at DESC, id DESC LIMIT $4",
        )
        .bind(user.id)
        .bind(c_at)
        .bind(c_id)
        .bind(limit + 1)
        .fetch_all(state.db.pool())
        .await
    } else {
        sqlx::query_as(
            "SELECT id, request_hash, request, provider, status, phase, \
                    plan, steps, result, error, approval_id, plan_hash, approval_expires_at, decision, \
                    event_seq, created_at, updated_at, started_at, finished_at, \
                    (approval_expires_at IS NOT NULL AND approval_expires_at <= clock_timestamp()) AS approval_expired \
               FROM assistant_runs \
              WHERE user_id = $1 \
              ORDER BY created_at DESC, id DESC LIMIT $2",
        )
        .bind(user.id)
        .bind(limit + 1)
        .fetch_all(state.db.pool())
        .await
    }
    .map_err(|_| {
        AssistantError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "server_error",
            "서버 오류입니다.",
            true,
        )
    })?;

    let has_more = rows.len() as i64 > limit;
    if has_more {
        rows.pop();
    }
    let next_cursor = if has_more {
        rows.last().and_then(|last| {
            let payload = json!([format_store_date(last.created_at), last.id.to_string()]);
            serde_json::to_vec(&payload)
                .ok()
                .map(|b| URL_SAFE_NO_PAD.encode(b))
        })
    } else {
        None
    };

    let mut ref_ids = Vec::new();
    let mut seen = HashSet::new();
    for r in &rows {
        collect_ref_file_ids(r, &mut ref_ids, &mut seen);
    }
    let files_map = load_visible_files_map(state, user, &ref_ids).await;
    let runs_json: Vec<Value> = rows
        .iter()
        .map(|r| project_run_view(r, &files_map))
        .collect();

    let capabilities = json!({
        "provider": if test_adapter_available(state) { "test" } else { "unconfigured" },
        "inference_available": false,
        "tools": ASSISTANT_TOOLS,
        "worker_required": true,
    });

    Ok(json!({
        "runs": runs_json,
        "next_cursor": next_cursor,
        "capabilities": capabilities,
    }))
}

pub async fn get_assistant_run(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(id_str): AxumPath<String>,
) -> Response {
    let (user, _) =
        match authenticate_assistant_token(&state, &ctx, &headers, "GET /api/assistant/runs/{id}")
            .await
        {
            Ok(v) => v,
            Err(res) => return res,
        };

    match get_assistant_run_inner(&state, &id_str, &user).await {
        Ok(val) => (StatusCode::OK, Json(val)).into_response(),
        Err(err) => {
            audit_assistant_deny(&state, &ctx, &user, &err).await;
            err.into_runs_response(&ctx, Some(&id_str))
        }
    }
}

async fn get_assistant_run_inner(
    state: &AppState,
    id_str: &str,
    user: &UserRow,
) -> Result<Value, AssistantError> {
    ensure_assistant_enabled()?;
    let run_id = Uuid::parse_str(id_str).map_err(|_| AssistantError::invalid())?;
    let run = load_owned_run(state, user.id, run_id).await?;
    let mut ref_ids = Vec::new();
    let mut seen = HashSet::new();
    collect_ref_file_ids(&run, &mut ref_ids, &mut seen);
    let files_map = load_visible_files_map(state, user, &ref_ids).await;
    Ok(project_run_view(&run, &files_map))
}

pub async fn post_assistant_run_cancel(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(id_str): AxumPath<String>,
    body: Bytes,
) -> Response {
    let (user, _) = match authenticate_assistant_token(
        &state,
        &ctx,
        &headers,
        "POST /api/assistant/runs/{id}/cancel",
    )
    .await
    {
        Ok(v) => v,
        Err(res) => return res,
    };

    match post_assistant_run_cancel_inner(&state, &ctx, &headers, &id_str, &body, &user).await {
        Ok((st, val)) => (st, Json(val)).into_response(),
        Err(err) => {
            audit_assistant_deny(&state, &ctx, &user, &err).await;
            err.into_runs_response(&ctx, Some(&id_str))
        }
    }
}

async fn post_assistant_run_cancel_inner(
    state: &AppState,
    ctx: &RequestContext,
    headers: &HeaderMap,
    id_str: &str,
    body: &Bytes,
    user: &UserRow,
) -> Result<(StatusCode, Value), AssistantError> {
    ensure_assistant_enabled()?;
    let map = parse_json_object_body(headers, body)?;
    if !map.is_empty() {
        return Err(AssistantError::invalid());
    }
    let run_id = Uuid::parse_str(id_str).map_err(|_| AssistantError::invalid())?;

    let mut tx = state.db.pool().begin().await.map_err(|_| {
        AssistantError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "server_error",
            "서버 오류입니다.",
            true,
        )
    })?;

    let mut r = load_owned_run_in_tx(&mut tx, user.id, run_id, true).await?;
    let is_final = FINAL_STATUSES.contains(&r.status.as_str());
    if !is_final && r.status != "cancel_requested" {
        r.status = "cancel_requested".to_string();
        r.phase = "cancelling".to_string();
        sqlx::query(
            "UPDATE assistant_runs SET status = $2, phase = $3, updated_at = clock_timestamp() \
              WHERE id = $1",
        )
        .bind(r.id)
        .bind(&r.status)
        .bind(&r.phase)
        .execute(&mut *tx)
        .await
        .map_err(|_| {
            AssistantError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "server_error",
                "서버 오류입니다.",
                true,
            )
        })?;
        append_run_event_in_tx(
            &mut tx,
            r.id,
            "phase.changed",
            &json!({ "status": r.status, "phase": r.phase }),
        )
        .await?;
    }

    tx.commit().await.map_err(|_| {
        AssistantError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "server_error",
            "서버 오류입니다.",
            true,
        )
    })?;

    let detail = json!({ "run_id": id_str, "run_status": r.status });
    let _ = state
        .db
        .insert_audit_log(
            &AuditInput {
                request_id: ctx.request_id,
                actor_id: Some(user.id),
                actor_name: Some(&user.username),
                actor_role: Some(&user.role),
                action: "assistant.cancel",
                target_type: Some("system"),
                target_id: None,
                target_name: None,
                access_level: None,
                result: "allow",
                reason: None,
                ip: ctx.client_ip.as_deref(),
                user_agent: ctx.user_agent.as_deref(),
                detail: Some(&detail),
                summary: "비서 실행 취소 요청",
            },
            &state.config.audit_log_file,
        )
        .await;

    let status_code = if is_final {
        StatusCode::OK
    } else {
        StatusCode::ACCEPTED
    };
    Ok((
        status_code,
        json!({ "run_id": id_str, "status": r.status }),
    ))
}

pub async fn post_assistant_run_confirm(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(id_str): AxumPath<String>,
    body: Bytes,
) -> Response {
    let (user, _) = match authenticate_assistant_token(
        &state,
        &ctx,
        &headers,
        "POST /api/assistant/runs/{id}/confirm",
    )
    .await
    {
        Ok(v) => v,
        Err(res) => return res,
    };

    match post_assistant_run_confirm_inner(&state, &ctx, &headers, &id_str, &body, &user).await {
        Ok((st, val)) => (st, Json(val)).into_response(),
        Err(err) => {
            audit_assistant_deny(&state, &ctx, &user, &err).await;
            err.into_runs_response(&ctx, Some(&id_str))
        }
    }
}

async fn post_assistant_run_confirm_inner(
    state: &AppState,
    ctx: &RequestContext,
    headers: &HeaderMap,
    id_str: &str,
    body: &Bytes,
    user: &UserRow,
) -> Result<(StatusCode, Value), AssistantError> {
    ensure_assistant_enabled()?;
    let map = parse_json_object_body(headers, body)?;
    if map.len() != 3
        || !map.contains_key("approval_id")
        || !map.contains_key("plan_hash")
        || !map.contains_key("decision")
    {
        return Err(AssistantError::invalid());
    }
    let approval_id = parse_uuid_str(map.get("approval_id"))?;
    let Some(plan_hash) = map.get("plan_hash").and_then(Value::as_str) else {
        return Err(AssistantError::invalid());
    };
    if plan_hash.len() != 64
        || !plan_hash
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    {
        return Err(AssistantError::invalid());
    }
    let Some(decision) = map.get("decision").and_then(Value::as_str) else {
        return Err(AssistantError::invalid());
    };
    if decision != "approve" && decision != "reject" {
        return Err(AssistantError::invalid());
    }
    let run_id = Uuid::parse_str(id_str).map_err(|_| AssistantError::invalid())?;

    let mut tx = state.db.pool().begin().await.map_err(|_| {
        AssistantError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "server_error",
            "서버 오류입니다.",
            true,
        )
    })?;

    let mut r = load_owned_run_in_tx(&mut tx, user.id, run_id, true).await?;
    let stored_plan_hash = r.plan_hash.as_deref().map(str::trim).unwrap_or("");
    if r.approval_id != Some(approval_id)
        || stored_plan_hash.is_empty()
        || !constant_time_eq(stored_plan_hash, plan_hash)
    {
        return Err(AssistantError::new(
            StatusCode::CONFLICT,
            "approval_mismatch",
            "현재 서버 실행 계획과 일치하지 않습니다.",
            false,
        ));
    }

    if let Some(prev) = r.decision.as_deref() {
        if prev != decision {
            return Err(AssistantError::new(
                StatusCode::CONFLICT,
                "approval_conflict",
                "이미 다른 결정으로 처리했습니다.",
                false,
            ));
        }
        tx.commit().await.map_err(|_| {
            AssistantError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "server_error",
                "서버 오류입니다.",
                true,
            )
        })?;
        return Ok((
            StatusCode::OK,
            json!({ "run_id": id_str, "status": r.status }),
        ));
    }

    if r.status != "awaiting_confirmation" {
        return Err(AssistantError::new(
            StatusCode::CONFLICT,
            "approval_state_conflict",
            "이 실행은 확인 대기 상태가 아닙니다.",
            false,
        ));
    }
    if r.approval_expired {
        return Err(AssistantError::new(
            StatusCode::CONFLICT,
            "approval_expired",
            "실행 확인 기한이 지났습니다.",
            false,
        ));
    }

    let status_code = if decision == "reject" {
        r.status = "cancelled".to_string();
        r.phase = "cancelled".to_string();
        let updated_steps = match r.steps.as_array() {
            Some(arr) => Value::Array(
                arr.iter()
                    .map(|s| {
                        let mut obj = s.as_object().cloned().unwrap_or_default();
                        if obj.get("status").and_then(Value::as_str) != Some("succeeded") {
                            obj.insert("status".to_string(), Value::String("cancelled".to_string()));
                        }
                        Value::Object(obj)
                    })
                    .collect(),
            ),
            None => r.steps.clone(),
        };
        sqlx::query(
            "UPDATE assistant_runs \
                SET status = 'cancelled', phase = 'cancelled', decision = 'reject', \
                    steps = $2, worker_id = NULL, lease_expires_at = NULL, \
                    finished_at = clock_timestamp(), updated_at = clock_timestamp() \
              WHERE id = $1",
        )
        .bind(r.id)
        .bind(&updated_steps)
        .execute(&mut *tx)
        .await
        .map_err(|_| {
            AssistantError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "server_error",
                "서버 오류입니다.",
                true,
            )
        })?;
        append_run_event_in_tx(
            &mut tx,
            r.id,
            "run.cancelled",
            &json!({ "status": "cancelled" }),
        )
        .await?;
        StatusCode::OK
    } else {
        r.status = "queued".to_string();
        r.phase = "queued".to_string();
        sqlx::query(
            "UPDATE assistant_runs \
                SET status = 'queued', phase = 'queued', decision = 'approve', \
                    updated_at = clock_timestamp() \
              WHERE id = $1",
        )
        .bind(r.id)
        .execute(&mut *tx)
        .await
        .map_err(|_| {
            AssistantError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "server_error",
                "서버 오류입니다.",
                true,
            )
        })?;
        append_run_event_in_tx(
            &mut tx,
            r.id,
            "phase.changed",
            &json!({ "status": "queued", "phase": "queued" }),
        )
        .await?;
        StatusCode::ACCEPTED
    };

    tx.commit().await.map_err(|_| {
        AssistantError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "server_error",
            "서버 오류입니다.",
            true,
        )
    })?;

    let detail = json!({ "run_id": id_str, "run_status": r.status });
    let _ = state
        .db
        .insert_audit_log(
            &AuditInput {
                request_id: ctx.request_id,
                actor_id: Some(user.id),
                actor_name: Some(&user.username),
                actor_role: Some(&user.role),
                action: "assistant.confirm",
                target_type: Some("system"),
                target_id: None,
                target_name: None,
                access_level: None,
                result: "allow",
                reason: None,
                ip: ctx.client_ip.as_deref(),
                user_agent: ctx.user_agent.as_deref(),
                detail: Some(&detail),
                summary: "비서 실행 승인 결정",
            },
            &state.config.audit_log_file,
        )
        .await;

    Ok((
        status_code,
        json!({ "run_id": id_str, "status": r.status }),
    ))
}

async fn project_event_payload(
    state: &AppState,
    user: &UserRow,
    r: &AssistantRunRow,
    ev: &AssistantEventRow,
) -> Value {
    let payload = match ev.name.as_str() {
        "artifact.created" => {
            let aid = ev
                .payload
                .get("artifact_id")
                .and_then(Value::as_str)
                .unwrap_or("");
            let fid = ev
                .payload
                .get("file_id")
                .and_then(Value::as_str)
                .and_then(|s| Uuid::parse_str(s).ok());
            if let Some(file_uuid) = fid {
                if let Ok(perms) = load_user_perms(state, &user.role).await {
                    if let Ok(file_row) = find_visible_file_meta(state, user, &perms, file_uuid).await {
                        json!({ "artifact": artifact_from_row(aid, &file_row) })
                    } else {
                        json!({ "artifact_id": aid, "available": false })
                    }
                } else {
                    json!({ "artifact_id": aid, "available": false })
                }
            } else {
                json!({ "artifact_id": aid, "available": false })
            }
        }
        "approval.required" => json!({ "approval": approval_json(r) }),
        _ => ev.payload.clone(),
    };
    json!({
        "run_id": r.id,
        "at": format_store_date(ev.created_at),
        "payload": payload,
    })
}

pub async fn get_assistant_run_events(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(id_str): AxumPath<String>,
) -> Response {
    let (user, token_id) = match authenticate_assistant_token(
        &state,
        &ctx,
        &headers,
        "GET /api/assistant/runs/{id}/events",
    )
    .await
    {
        Ok(v) => v,
        Err(res) => return res,
    };

    if let Err(err) = ensure_assistant_enabled() {
        audit_assistant_deny(&state, &ctx, &user, &err).await;
        return err.into_runs_response(&ctx, Some(&id_str));
    }

    let run_id = match Uuid::parse_str(&id_str) {
        Ok(id) => id,
        Err(_) => {
            let err = AssistantError::invalid();
            return err.into_runs_response(&ctx, Some(&id_str));
        }
    };

    let initial_run = match load_owned_run(&state, user.id, run_id).await {
        Ok(r) => r,
        Err(err) => {
            audit_assistant_deny(&state, &ctx, &user, &err).await;
            return err.into_runs_response(&ctx, Some(&id_str));
        }
    };

    let raw_after = headers
        .get("last-event-id")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("0");
    if raw_after.is_empty()
        || raw_after.len() > 9
        || !raw_after.bytes().all(|b| b.is_ascii_digit())
    {
        return AssistantError::invalid().into_runs_response(&ctx, Some(&id_str));
    }
    let mut after: i32 = match raw_after.parse() {
        Ok(n) => n,
        Err(_) => return AssistantError::invalid().into_runs_response(&ctx, Some(&id_str)),
    };
    if after > initial_run.event_seq {
        let err = AssistantError::new(
            StatusCode::CONFLICT,
            "event_cursor_invalid",
            "현재 실행의 마지막 이벤트 이후 번호입니다.",
            false,
        );
        audit_assistant_deny(&state, &ctx, &user, &err).await;
        return err.into_runs_response(&ctx, Some(&id_str));
    }

    let (mut writer, reader) = tokio::io::duplex(16 * 1024);
    let state_bg = state.clone();
    let ctx_bg = ctx.clone();
    let user_bg = user.clone();
    let id_str_bg = id_str.clone();

    tokio::spawn(async move {
        if writer.write_all(b"retry: 1000\n\n").await.is_err() {
            return;
        }
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut next_heartbeat = Instant::now();

        loop {
            let fresh = match load_fresh_user(&state_bg, user_bg.id, token_id).await {
                Ok(f) => f,
                Err(err) => {
                    let payload = json!({ "error": err.payload(&ctx_bg, Some(&id_str_bg)) });
                    let frame = format!("event: stream.error\ndata: {payload}\n\n");
                    let _ = writer.write_all(frame.as_bytes()).await;
                    break;
                }
            };
            let mut active_user = user_bg.clone();
            active_user.role = fresh.role;
            active_user.team_id = fresh.team_id;

            let r = match load_owned_run(&state_bg, user_bg.id, run_id).await {
                Ok(r) => r,
                Err(err) => {
                    let payload = json!({ "error": err.payload(&ctx_bg, Some(&id_str_bg)) });
                    let frame = format!("event: stream.error\ndata: {payload}\n\n");
                    let _ = writer.write_all(frame.as_bytes()).await;
                    break;
                }
            };

            let events: Vec<AssistantEventRow> = sqlx::query_as(
                "SELECT seq, name, payload, created_at FROM assistant_events \
                  WHERE run_id = $1 AND seq > $2 ORDER BY seq LIMIT 100",
            )
            .bind(run_id)
            .bind(after)
            .fetch_all(state_bg.db.pool())
            .await
            .unwrap_or_default();

            for ev in events {
                let data = project_event_payload(&state_bg, &active_user, &r, &ev).await;
                let frame = format!("id: {}\nevent: {}\ndata: {data}\n\n", ev.seq, ev.name);
                if writer.write_all(frame.as_bytes()).await.is_err() {
                    return;
                }
                after = ev.seq;
            }

            if FINAL_STATUSES.contains(&r.status.as_str()) && after >= r.event_seq {
                break;
            }
            if Instant::now() >= deadline {
                break;
            }
            if Instant::now() >= next_heartbeat {
                if writer.write_all(b": heartbeat\n\n").await.is_err() {
                    return;
                }
                next_heartbeat = Instant::now() + Duration::from_secs(3);
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    });

    let stream = ReaderStream::new(reader);
    let mut res = Response::new(Body::from_stream(stream));
    *res.status_mut() = StatusCode::OK;
    let resp_headers = res.headers_mut();
    resp_headers.insert(
        CONTENT_TYPE,
        HeaderValue::from_static("text/event-stream; charset=utf-8"),
    );
    resp_headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp_headers.insert(
        HeaderName::from_static("x-accel-buffering"),
        HeaderValue::from_static("no"),
    );
    res
}

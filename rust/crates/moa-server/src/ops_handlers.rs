//! 관리자 서버 운영 · 워치독 화면과 API.
//!
//! - `GET  /tbox/admin/servers`                 관리자 서버·워치독 콘솔 (15분 재인증)
//! - `GET  /tbox/api/admin/ops/overview`        전체 서버 요약·알림·워치독·작업 목록
//! - `GET  /tbox/api/admin/ops/servers/{id}`    서버 상세 정보·추이 그래프·유닛·컨테이너
//! - `GET  /tbox/api/admin/ops/security`        보안 점검 목록
//! - `POST /tbox/api/admin/ops/security/ack`    보안 점검 확인 완료 표시/해제 (CSRF)
//! - `GET  /tbox/api/admin/ops/jobs`            작업 실행 이력
//! - `GET  /tbox/api/admin/ops/jobs/{id}`       단일 작업 상태·출력
//! - `POST /tbox/api/admin/ops/actions`         허용 목록 기반 작업 실행 (CSRF + 사유 + 고위험 OTP)
//! - `GET  /tbox/api/admin/ops/watchdog`        워치독 대상·사건 타임라인
//! - `POST /tbox/api/admin/ops/watchdog/read`   워치독 알림 읽음 처리 (CSRF)
//! - `POST /tbox/api/admin/ops/watchdog/test`   워치독 시험 경보 발송 (CSRF)
//! - `POST /tbox/api/ops/watchdog/events`       외부 워치독 장애/복구 웹훅 (Bearer 토큰)

use axum::extract::{Extension, Path, State};
use axum::http::header::{AUTHORIZATION, CACHE_CONTROL};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use chrono::Utc;
use moa_core::security::{constant_time_eq, validate_reason_text};
use moa_core::totp;
use moa_db::audit::AuditInput;
use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

use crate::middleware::{
    parse_design_prefs, require_admin_sudo, sidebar_collapsed_from_headers, RequestContext,
};
use crate::ops::{self, ActionRequest, OpsActionError, OpsIngestError, WatchdogEventInput};
use crate::router::{no_store_html, to_page_user, AppState};
use moa_web::html::escape_html;
use moa_web::shell::{render_module_shell, ModuleShellExtra, ShellModule, ShellOptions};

fn json_err(status: StatusCode, msg: &'static str) -> Response {
    let mut res = (status, Json(json!({ "error": msg }))).into_response();
    res.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    res
}

fn no_store_json<T: serde::Serialize>(status: StatusCode, body: T) -> Response {
    let mut res = (status, Json(body)).into_response();
    res.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    res
}

pub fn render_app_body(csrf: &str) -> String {
    format!(
        r##"<header class="page-head">
  <div class="page-head__text">
    <h1 class="page-head__title">서버 · 워치독</h1>
    <p class="page-head__sub">MOA와 연결 노드의 자원, 도커 컨테이너, 보안 점검, 외부 워치독 장애·복구 상태를 확인하고 허용된 조치만 실행합니다. <a href="/tbox/admin">관리자 페이지로 돌아가기</a></p>
  </div>
  <div class="page-head__actions">
    <button type="button" class="btn btn--quiet" data-help-open><span class="icon" data-icon="help"></span><span>사용 방법</span></button>
  </div>
</header>
<section id="ops-app" class="ops" data-api-base="/tbox/api/admin/ops" data-csrf="{csrf}" aria-live="polite">
  <p class="help">서버 상태와 워치독 기록을 불러오는 중입니다…</p>
</section>"##,
        csrf = escape_html(csrf),
    )
}

pub async fn admin_servers_page(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let sess = match require_admin_sudo(
        &state,
        &ctx,
        &headers,
        "role:Admin",
        "GET /admin/servers",
        true,
        Some("/tbox/admin/servers"),
        Some("admin_servers"),
        false,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };

    let csrf = moa_core::security::csrf_token(&sess.session_id, &state.config.app_secret);
    let prefs = parse_design_prefs(&headers, sess.user.high_contrast);
    let opts = ShellOptions {
        title: "서버 · 워치독",
        active_nav: "admin-servers",
        page_key: "admin-servers",
        msg_top: false,
        help_key: Some("admin-servers"),
        alerts_pwa: false,
        acting: sess.acting,
        real_role: &sess.real_role,
        acting_team_name: None,
        sidebar_collapsed: sidebar_collapsed_from_headers(&headers),
    };
    let extra = ModuleShellExtra {
        module: ShellModule::Tbox,
        cafe_area: false,
        palette_ver: None,
        page_css: &["ops.css"],
        extra_defer_scripts: &["ops.js"],
        page_kind: None,
        sidebar_projects: &[],
        sidebar_projects_more: false,
    };
    no_store_html(
        StatusCode::OK,
        render_module_shell(
            &state.config.public_assets_dir,
            &state.config.repo_root,
            &prefs,
            &to_page_user(&sess.user),
            &opts,
            &extra,
            &render_app_body(&csrf),
        ),
    )
}

pub async fn get_ops_overview(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let sess = match require_admin_sudo(
        &state,
        &ctx,
        &headers,
        "role:Admin",
        "GET /api/admin/ops/overview",
        false,
        None,
        None,
        false,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };

    let dir = state.config.ops_data_dir.clone();
    let store = state.ops_store.clone();
    let uid = sess.user.id;
    let Ok(ov) = tokio::task::spawn_blocking(move || {
        ops::load_overview(dir.as_deref(), &store, uid)
    })
    .await
    else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    };
    no_store_json(StatusCode::OK, ov)
}

pub async fn get_ops_server_detail(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    if let Err(res) = require_admin_sudo(
        &state,
        &ctx,
        &headers,
        "role:Admin",
        "GET /api/admin/ops/servers/{id}",
        false,
        None,
        None,
        false,
    )
    .await
    {
        return res;
    }

    if !ops::is_valid_server_id(&id) {
        return json_err(StatusCode::BAD_REQUEST, "서버 ID 형식이 올바르지 않습니다");
    }

    let dir = state.config.ops_data_dir.clone();
    let store = state.ops_store.clone();
    let Ok(detail) = tokio::task::spawn_blocking(move || {
        ops::load_server_detail(dir.as_deref(), &store, &id)
    })
    .await
    else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    };
    match detail {
        Some(d) => no_store_json(StatusCode::OK, d),
        None => json_err(StatusCode::NOT_FOUND, "서버를 찾을 수 없습니다"),
    }
}

pub async fn get_ops_security(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    if let Err(res) = require_admin_sudo(
        &state,
        &ctx,
        &headers,
        "role:Admin",
        "GET /api/admin/ops/security",
        false,
        None,
        None,
        false,
    )
    .await
    {
        return res;
    }

    let dir = state.config.ops_data_dir.clone();
    let store = state.ops_store.clone();
    let Ok(rep) = tokio::task::spawn_blocking(move || ops::load_security_report(dir.as_deref(), &store)).await
    else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    };
    no_store_json(StatusCode::OK, rep)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SecurityAckPayload {
    pub check_id: String,
    pub acked: bool,
    #[serde(default)]
    pub note: Option<String>,
}

pub async fn post_ops_security_ack(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Json(payload): Json<SecurityAckPayload>,
) -> Response {
    let sess = match require_admin_sudo(
        &state,
        &ctx,
        &headers,
        "role:Admin",
        "POST /api/admin/ops/security/ack",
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

    let dir = state.config.ops_data_dir.clone();
    let store = state.ops_store.clone();
    let check_id = payload.check_id.clone();
    let acked = payload.acked;
    let note = payload.note.clone();
    let actor = sess.user.username.clone();

    let Ok(res) = tokio::task::spawn_blocking(move || {
        ops::set_security_ack(
            dir.as_deref(),
            &store,
            &check_id,
            acked,
            note.as_deref(),
            &actor,
        )
    })
    .await
    else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    };

    match res {
        Ok(report) => {
            let detail = json!({
                "check_id": payload.check_id,
                "acked": payload.acked,
                "note": payload.note,
            });
            let _ = state
                .db
                .insert_audit_log(
                    &AuditInput {
                        request_id: ctx.request_id,
                        actor_id: Some(sess.user.id),
                        actor_name: Some(&sess.user.username),
                        actor_role: Some(&sess.user.role),
                        action: "ops.security.ack",
                        target_type: Some("system"),
                        target_id: None,
                        target_name: Some(&payload.check_id),
                        access_level: None,
                        result: "allow",
                        reason: None,
                        ip: ctx.client_ip.as_deref(),
                        user_agent: ctx.user_agent.as_deref(),
                        detail: Some(&detail),
                        summary: if payload.acked {
                            "보안 점검 항목 확인 완료"
                        } else {
                            "보안 점검 항목 확인 해제"
                        },
                    },
                    &state.config.audit_log_file,
                )
                .await;
            no_store_json(StatusCode::OK, report)
        }
        Err(OpsActionError::BadRequest(msg)) => json_err(StatusCode::BAD_REQUEST, msg),
        Err(OpsActionError::NotFound(msg)) => json_err(StatusCode::NOT_FOUND, msg),
        Err(OpsActionError::Storage(msg)) => json_err(StatusCode::INTERNAL_SERVER_ERROR, msg),
    }
}

pub async fn get_ops_jobs(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    if let Err(res) = require_admin_sudo(
        &state,
        &ctx,
        &headers,
        "role:Admin",
        "GET /api/admin/ops/jobs",
        false,
        None,
        None,
        false,
    )
    .await
    {
        return res;
    }

    let dir = state.config.ops_data_dir.clone();
    let store = state.ops_store.clone();
    let Ok(jobs) = tokio::task::spawn_blocking(move || ops::list_jobs(dir.as_deref(), &store)).await
    else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    };
    no_store_json(StatusCode::OK, json!({ "jobs": jobs }))
}

pub async fn get_ops_job_detail(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    if let Err(res) = require_admin_sudo(
        &state,
        &ctx,
        &headers,
        "role:Admin",
        "GET /api/admin/ops/jobs/{id}",
        false,
        None,
        None,
        false,
    )
    .await
    {
        return res;
    }

    let Ok(job_id) = Uuid::parse_str(&id) else {
        return json_err(StatusCode::BAD_REQUEST, "작업 ID 형식이 올바르지 않습니다");
    };

    let dir = state.config.ops_data_dir.clone();
    let store = state.ops_store.clone();
    let Ok(found) = tokio::task::spawn_blocking(move || ops::get_job(dir.as_deref(), &store, job_id)).await
    else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    };
    match found {
        Some(job) => no_store_json(StatusCode::OK, job),
        None => json_err(StatusCode::NOT_FOUND, "작업을 찾을 수 없습니다"),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpsActionPayload {
    pub server_id: String,
    pub action_id: String,
    #[serde(default)]
    pub target: Option<String>,
    pub reason_text: String,
    #[serde(default)]
    pub otp: Option<String>,
}

async fn audit_ops_action(
    state: &AppState,
    ctx: &RequestContext,
    sess: &moa_db::auth::SessionUser,
    target_name: &str,
    result: &str,
    reason: Option<&str>,
    detail: Option<&Value>,
    summary: &str,
) {
    let _ = state
        .db
        .insert_audit_log(
            &AuditInput {
                request_id: ctx.request_id,
                actor_id: Some(sess.user.id),
                actor_name: Some(&sess.user.username),
                actor_role: Some(&sess.user.role),
                action: "ops.action",
                target_type: Some("system"),
                target_id: None,
                target_name: Some(target_name),
                access_level: None,
                result,
                reason,
                ip: ctx.client_ip.as_deref(),
                user_agent: ctx.user_agent.as_deref(),
                detail,
                summary,
            },
            &state.config.audit_log_file,
        )
        .await;
}

pub async fn post_ops_action(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Json(payload): Json<OpsActionPayload>,
) -> Response {
    let sess = match require_admin_sudo(
        &state,
        &ctx,
        &headers,
        "role:Admin",
        "POST /api/admin/ops/actions",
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

    let Some(spec) = ops::find_action(&payload.action_id) else {
        let d = json!({ "action_id": payload.action_id, "server_id": payload.server_id });
        audit_ops_action(
            &state,
            &ctx,
            &sess,
            &payload.server_id,
            "deny",
            Some("disallowed_action"),
            Some(&d),
            "허용 목록 밖의 서버 작업 거부",
        )
        .await;
        return json_err(StatusCode::BAD_REQUEST, "허용되지 않은 작업입니다");
    };

    let Some(reason_text) = validate_reason_text(&payload.reason_text) else {
        return json_err(StatusCode::BAD_REQUEST, "작업 사유를 입력하세요 (1~500자)");
    };

    if spec.requires_totp {
        let otp = payload.otp.as_deref().map(str::trim).unwrap_or("");
        if !totp::is_valid_code(otp) {
            return json_err(
                StatusCode::BAD_REQUEST,
                "고위험 작업에는 인증 앱의 6자리 코드가 필요합니다",
            );
        }
        if !sess.user.mfa_enabled {
            return json_err(StatusCode::BAD_REQUEST, "먼저 2단계 인증을 설정해야 합니다");
        }
        let Some(secret) = sess.user.mfa_secret.as_deref() else {
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
        };
        let now = Utc::now().timestamp();
        let Some(step) = totp::verify_step(secret, otp, 0, now) else {
            let _ = state.db.record_failed_login(sess.user.id).await;
            let d = json!({ "action_id": spec.id, "server_id": payload.server_id });
            audit_ops_action(
                &state,
                &ctx,
                &sess,
                &payload.server_id,
                "deny",
                Some("bad_code"),
                Some(&d),
                "고위험 서버 작업 거부 (인증 코드 오류)",
            )
            .await;
            return json_err(StatusCode::BAD_REQUEST, "인증 앱 코드가 올바르지 않습니다");
        };
        if !matches!(state.db.try_advance_mfa_step(sess.user.id, step).await, Ok(true)) {
            let _ = state.db.record_failed_login(sess.user.id).await;
            let d = json!({ "action_id": spec.id, "server_id": payload.server_id });
            audit_ops_action(
                &state,
                &ctx,
                &sess,
                &payload.server_id,
                "deny",
                Some("code_reused"),
                Some(&d),
                "고위험 서버 작업 거부 (이미 사용된 코드)",
            )
            .await;
            return json_err(
                StatusCode::BAD_REQUEST,
                "이미 사용한 코드입니다. 다음 코드를 입력하세요",
            );
        }
    }

    let dir = state.config.ops_data_dir.clone();
    let store = state.ops_store.clone();
    let req = ActionRequest {
        server_id: payload.server_id.clone(),
        action_id: spec.id.to_string(),
        target: payload.target.clone(),
        reason_text: reason_text.clone(),
        actor: sess.user.username.clone(),
    };
    let Ok(res) = tokio::task::spawn_blocking(move || ops::create_action_job(dir.as_deref(), &store, req)).await
    else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    };

    match res {
        Ok(job) => {
            let d = json!({
                "job_id": job.job_id,
                "action_id": job.action_id,
                "server_id": job.server_id,
                "target": job.target,
                "reason_text": reason_text,
                "status": job.status,
            });
            audit_ops_action(
                &state,
                &ctx,
                &sess,
                &job.server_id,
                "allow",
                None,
                Some(&d),
                &format!("서버 작업 요청 ({})", spec.label),
            )
            .await;
            no_store_json(StatusCode::OK, json!({ "job": job }))
        }
        Err(OpsActionError::BadRequest(msg)) => json_err(StatusCode::BAD_REQUEST, msg),
        Err(OpsActionError::NotFound(msg)) => json_err(StatusCode::NOT_FOUND, msg),
        Err(OpsActionError::Storage(msg)) => json_err(StatusCode::INTERNAL_SERVER_ERROR, msg),
    }
}

pub async fn get_ops_watchdog(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let sess = match require_admin_sudo(
        &state,
        &ctx,
        &headers,
        "role:Admin",
        "GET /api/admin/ops/watchdog",
        false,
        None,
        None,
        false,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };

    let dir = state.config.ops_data_dir.clone();
    let store = state.ops_store.clone();
    let uid = sess.user.id;
    let Ok(rep) = tokio::task::spawn_blocking(move || ops::load_watchdog_report(dir.as_deref(), &store, uid)).await
    else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    };
    no_store_json(StatusCode::OK, rep)
}

pub async fn post_ops_watchdog_read(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let sess = match require_admin_sudo(
        &state,
        &ctx,
        &headers,
        "role:Admin",
        "POST /api/admin/ops/watchdog/read",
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

    let dir = state.config.ops_data_dir.clone();
    let store = state.ops_store.clone();
    let uid = sess.user.id;
    let Ok(res) = tokio::task::spawn_blocking(move || ops::mark_watchdog_read(dir.as_deref(), &store, uid)).await
    else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    };
    match res {
        Ok(read_at) => no_store_json(
            StatusCode::OK,
            json!({ "ok": true, "read_at": read_at, "unread_count": 0 }),
        ),
        Err(OpsActionError::Storage(msg)) => json_err(StatusCode::INTERNAL_SERVER_ERROR, msg),
        Err(_) => json_err(StatusCode::BAD_REQUEST, "잘못된 요청입니다"),
    }
}

pub async fn post_ops_watchdog_test(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let sess = match require_admin_sudo(
        &state,
        &ctx,
        &headers,
        "role:Admin",
        "POST /api/admin/ops/watchdog/test",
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

    let event_id = Uuid::new_v4();
    let dir = state.config.ops_data_dir.clone();
    let audit_file = state.config.audit_log_file.clone();
    let store = state.ops_store.clone();
    let actor = sess.user.username.clone();

    let Ok(res) = tokio::task::spawn_blocking(move || {
        ops::ingest_watchdog_event(
            dir.as_deref(),
            &audit_file,
            &store,
            WatchdogEventInput {
                event_id,
                event_type: "recovery".to_string(),
                severity: "info".to_string(),
                source: "admin-console".to_string(),
                target: "moa-watchdog".to_string(),
                title: "워치독 알림 경로 시험".to_string(),
                detail: format!("관리자({})가 워치독 경보·메신저 연동 시험을 실행했습니다.", actor),
                recovery_action: None,
                timestamp: None,
            },
        )
    })
    .await
    else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    };

    let Ok(ingested) = res else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "시험 알림 기록에 실패했습니다");
    };

    let mut dm_sent = 0usize;
    if let Some(ref sender) = state.config.ops_watchdog_sender_user {
        let body = ops::format_watchdog_dm_body(&ingested.stored_event);
        if let Ok(cnt) = state
            .db
            .deliver_watchdog_messenger_alerts(sender, &body, ingested.event_id)
            .await
        {
            dm_sent = cnt;
        }
    }

    let detail = json!({
        "event_id": ingested.event_id,
        "alerts_log_written": ingested.alerts_log_written,
        "dm_sent": dm_sent,
    });
    let _ = state
        .db
        .insert_audit_log(
            &AuditInput {
                request_id: ctx.request_id,
                actor_id: Some(sess.user.id),
                actor_name: Some(&sess.user.username),
                actor_role: Some(&sess.user.role),
                action: "ops.watchdog.test",
                target_type: Some("system"),
                target_id: None,
                target_name: Some("moa-watchdog"),
                access_level: None,
                result: "allow",
                reason: None,
                ip: ctx.client_ip.as_deref(),
                user_agent: ctx.user_agent.as_deref(),
                detail: Some(&detail),
                summary: "워치독 시험 경보 전송",
            },
            &state.config.audit_log_file,
        )
        .await;

    no_store_json(
        StatusCode::OK,
        json!({
            "ok": true,
            "event": ingested.stored_event,
            "alerts_log_written": ingested.alerts_log_written,
            "dm_sent": dm_sent,
        }),
    )
}

pub fn extract_bearer_token(headers: &HeaderMap) -> Option<&str> {
    let raw = headers.get(AUTHORIZATION)?.to_str().ok()?.trim();
    let tok = raw
        .strip_prefix("Bearer ")
        .or_else(|| raw.strip_prefix("bearer "))?
        .trim();
    if tok.is_empty() {
        None
    } else {
        Some(tok)
    }
}

pub async fn post_watchdog_event(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Json(payload): Json<WatchdogEventInput>,
) -> Response {
    let Some(ref expected) = state.config.ops_watchdog_token else {
        return json_err(
            StatusCode::SERVICE_UNAVAILABLE,
            "워치독 웹훅이 설정되지 않았습니다",
        );
    };

    let provided = extract_bearer_token(&headers).unwrap_or("");
    if !constant_time_eq(provided, expected) {
        let _ = state
            .db
            .insert_audit_log(
                &AuditInput {
                    request_id: ctx.request_id,
                    actor_id: None,
                    actor_name: None,
                    actor_role: None,
                    action: "ops.watchdog.ingest",
                    target_type: Some("system"),
                    target_id: None,
                    target_name: Some("watchdog"),
                    access_level: None,
                    result: "deny",
                    reason: Some("bad_token"),
                    ip: ctx.client_ip.as_deref(),
                    user_agent: ctx.user_agent.as_deref(),
                    detail: None,
                    summary: "워치독 웹훅 인증 거부",
                },
                &state.config.audit_log_file,
            )
            .await;
        return json_err(StatusCode::UNAUTHORIZED, "인증에 실패했습니다");
    }

    let dir = state.config.ops_data_dir.clone();
    let audit_file = state.config.audit_log_file.clone();
    let store = state.ops_store.clone();
    let Ok(res) = tokio::task::spawn_blocking(move || {
        ops::ingest_watchdog_event(dir.as_deref(), &audit_file, &store, payload)
    })
    .await
    else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    };

    let ingested = match res {
        Ok(v) => v,
        Err(OpsIngestError::BadRequest(msg)) => return json_err(StatusCode::BAD_REQUEST, msg),
        Err(OpsIngestError::Storage(msg)) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, msg),
    };

    let mut dm_sent = 0usize;
    if !ingested.deduplicated && ingested.stored_event.event_type != "heartbeat" {
        if let Some(ref sender) = state.config.ops_watchdog_sender_user {
            let body = ops::format_watchdog_dm_body(&ingested.stored_event);
            match state
                .db
                .deliver_watchdog_messenger_alerts(sender, &body, ingested.event_id)
                .await
            {
                Ok(cnt) => dm_sent = cnt,
                Err(e) => {
                    tracing::warn!(error = %e, "failed to deliver watchdog messenger DM");
                }
            }
        }
    }

    let detail = json!({
        "event_id": ingested.event_id,
        "event_type": ingested.stored_event.event_type,
        "severity": ingested.stored_event.severity,
        "source": ingested.stored_event.source,
        "target": ingested.stored_event.target,
        "deduplicated": ingested.deduplicated,
        "alerts_log_written": ingested.alerts_log_written,
        "dm_sent": dm_sent,
    });
    let _ = state
        .db
        .insert_audit_log(
            &AuditInput {
                request_id: ctx.request_id,
                actor_id: None,
                actor_name: Some(&ingested.stored_event.source),
                actor_role: None,
                action: "ops.watchdog.ingest",
                target_type: Some("system"),
                target_id: None,
                target_name: Some(&ingested.stored_event.target),
                access_level: None,
                result: "allow",
                reason: None,
                ip: ctx.client_ip.as_deref(),
                user_agent: ctx.user_agent.as_deref(),
                detail: Some(&detail),
                summary: &format!("워치독 이벤트 수신: {}", ingested.stored_event.title),
            },
            &state.config.audit_log_file,
        )
        .await;

    no_store_json(
        StatusCode::OK,
        json!({
            "ok": true,
            "event_id": ingested.event_id,
            "deduplicated": ingested.deduplicated,
            "alerts_log_written": ingested.alerts_log_written,
            "dm_sent": dm_sent,
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_body_mounts_ops_container_and_escapes_csrf() {
        let html = render_app_body("tok\"<script>");
        assert!(html.contains(r#"id="ops-app""#));
        assert!(html.contains(r#"data-api-base="/tbox/api/admin/ops""#));
        assert!(!html.contains("<script>"));
        assert!(html.contains("&quot;&lt;script&gt;"));
    }

    #[test]
    fn extracts_bearer_token_cleanly() {
        let mut h = HeaderMap::new();
        assert!(extract_bearer_token(&h).is_none());

        h.insert(AUTHORIZATION, HeaderValue::from_static("Basic abc"));
        assert!(extract_bearer_token(&h).is_none());

        h.insert(AUTHORIZATION, HeaderValue::from_static("Bearer   "));
        assert!(extract_bearer_token(&h).is_none());

        h.insert(AUTHORIZATION, HeaderValue::from_static("Bearer secret-token-123"));
        assert_eq!(extract_bearer_token(&h), Some("secret-token-123"));
    }
}

use std::collections::HashMap;

use axum::extract::{Extension, Path as AxumPath, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use chrono::{DateTime, Utc};
use moa_core::authz::{decide_user_change, UserChangeDecision};
use moa_core::security::hash_argon2id_password;
use rand::rngs::OsRng;
use rand::RngCore;
use moa_db::audit::AuditInput;
use moa_db::consents::ProcessDeletionOutcome;
use serde::Deserialize;
use serde_json::json;

use crate::middleware::{
    check_forced_gate, parse_design_prefs, redirect_found, require_admin_sudo,
    require_gated_api_session, resolve_session_with_ip, RequestContext,
};
use crate::router::{no_store_html, to_page_user, AppState};
use moa_web::{assets::load_legal_docs_config, canon_pages};

pub fn ai_notice_json() -> serde_json::Value {
    json!({
        "title": "AI 기능 — 국외 전송 동의",
        "rows": [
            ["받는 곳", "Google LLC (Gemini API)"],
            ["나라", "미국 등 Google 이 데이터를 처리하는 나라"],
            ["보내는 것", "질문·앞 대화(최대 10턴)·다듬을 글(상대 메시지 포함 가능)·사진(위치 정보 제거)·장소·날짜"],
            ["언제·어떻게", "AI 기능을 실행할 때 암호화된 통신으로"],
            ["보유·이용", "무료 등급이라 Google 이 받은 내용을 자사 상품과 AI 모델 개선에 쓸 수 있고, 계정 정보와 분리한 상태로 Google 의 검토자가 읽을 수 있습니다. 보관 기간은 Google 의 정책에 따릅니다"],
            ["거부하면", "AI 기능만 쓸 수 없고, 서비스의 다른 기능은 그대로 쓸 수 있습니다"]
        ],
        "note": "민감한 정보나 남의 개인정보는 보내지 마세요. 동의는 「약관·동의」 화면에서 언제든 철회할 수 있습니다.",
        "policy_url": "/tbox/privacy#ai-overseas"
    })
}

fn sanitize_return_path(raw: Option<&str>) -> Option<&str> {
    let p = raw?;
    if (p.starts_with("/tbox/") || p.starts_with("/community/")) && !p.contains("//") && p.len() <= 200 {
        Some(p)
    } else {
        None
    }
}

pub async fn consent_page(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let Some(sess) = resolve_session_with_ip(&state, &headers, ctx.client_ip.as_deref()).await else {
        return redirect_found("/tbox/login?to=/tbox/consent");
    };
    if let Some(blocked) = check_forced_gate(&state, &ctx, &sess, "GET /consent", true, false).await {
        return blocked;
    }

    let meta = load_legal_docs_config(&state.config.repo_root);
    let summary = match state.db.consent_summary(sess.user.id, &meta.versions).await {
        Ok(s) => s,
        Err(e) => {
            tracing::error!("consent summary failed: {e}");
            return (StatusCode::INTERNAL_SERVER_ERROR, "서버 오류").into_response();
        }
    };

    let mut fmt_consents: HashMap<String, Option<(String, String)>> = HashMap::new();
    for (k, v) in summary.consents {
        fmt_consents.insert(
            k,
            v.map(|c| {
                let kst = chrono::FixedOffset::east_opt(9 * 3600).unwrap();
                let when = c.at.with_timezone(&kst).format("%Y-%m-%d %H:%M").to_string();
                (c.version, when)
            }),
        );
    }

    let prefs = parse_design_prefs(&headers, sess.user.high_contrast);
    let to_path = sanitize_return_path(q.get("to").map(String::as_str));
    let html = canon_pages::render_consent_page(
        &state.config.public_assets_dir,
        &prefs,
        &to_page_user(&sess.user),
        summary.required,
        summary.ai_overseas,
        &fmt_consents,
        to_path,
    );
    no_store_html(StatusCode::OK, html)
}

pub async fn get_me_consents(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let sess = match require_gated_api_session(&state, &ctx, &headers, "GET /api/me/consents", false).await {
        Ok(s) => s,
        Err(res) => return res,
    };
    let meta = load_legal_docs_config(&state.config.repo_root);
    match state.db.consent_summary(sess.user.id, &meta.versions).await {
        Ok(summary) => (
            StatusCode::OK,
            Json(json!({
                "current": summary.current,
                "required": summary.required,
                "ai_overseas": summary.ai_overseas,
                "consents": summary.consents,
                "notice": ai_notice_json(),
            })),
        )
            .into_response(),
        Err(e) => {
            tracing::error!("get_me_consents error: {e}");
            (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": "서버 오류" }))).into_response()
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConsentPostRequest {
    pub doc: String,
    #[serde(default)]
    pub action: Option<String>,
}

pub async fn post_me_consents(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Json(payload): Json<ConsentPostRequest>,
) -> Response {
    let sess = match require_gated_api_session(&state, &ctx, &headers, "POST /api/me/consents", true).await {
        Ok(s) => s,
        Err(res) => return res,
    };
    let action = payload.action.as_deref().unwrap_or("agree");
    let valid = matches!(
        (payload.doc.as_str(), action),
        ("terms", "agree") | ("ai_overseas", "agree") | ("ai_overseas", "withdraw")
    );
    if !valid {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "요청 값이 올바르지 않습니다" })),
        )
            .into_response();
    }

    let meta = load_legal_docs_config(&state.config.repo_root);
    match state
        .db
        .record_consent_action_tx(
            sess.user.id,
            &payload.doc,
            action,
            &meta.versions,
            ctx.client_ip.as_deref(),
        )
        .await
    {
        Ok((changed, summary)) => {
            if changed {
                let audit_action = if action == "withdraw" {
                    "consent.withdraw"
                } else {
                    "consent.agree"
                };
                let detail = json!({
                    "doc": payload.doc,
                    "action": action,
                    "versions": summary.current,
                });
                let _ = state
                    .db
                    .insert_audit_log(
                        &AuditInput {
                            request_id: ctx.request_id,
                            actor_id: Some(sess.user.id),
                            actor_name: Some(&sess.user.username),
                            actor_role: Some(&sess.user.role),
                            action: audit_action,
                            target_type: Some("user"),
                            target_id: Some(sess.user.id),
                            target_name: Some(&sess.user.username),
                            access_level: None,
                            result: "allow",
                            reason: None,
                            ip: ctx.client_ip.as_deref(),
                            user_agent: ctx.user_agent.as_deref(),
                            detail: Some(&detail),
                            summary: if action == "withdraw" {
                                "약관·국외 전송 동의 철회"
                            } else {
                                "약관·처리방침 동의"
                            },
                        },
                        &state.config.audit_log_file,
                    )
                    .await;
            }
            (
                StatusCode::OK,
                Json(json!({
                    "ok": true,
                    "changed": changed,
                    "current": summary.current,
                    "required": summary.required,
                    "ai_overseas": summary.ai_overseas,
                    "consents": summary.consents,
                })),
            )
                .into_response()
        }
        Err(e) => {
            tracing::error!("record consent failed: {e}");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": "서버 오류" })),
            )
                .into_response()
        }
    }
}

pub async fn get_me_delete_request(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let sess = match require_gated_api_session(&state, &ctx, &headers, "GET /api/me/delete-request", false).await {
        Ok(s) => s,
        Err(res) => return res,
    };
    match state.db.get_open_deletion_request(sess.user.id).await {
        Ok(req) => (StatusCode::OK, Json(json!({ "request": req }))).into_response(),
        Err(e) => {
            tracing::error!("get_me_delete_request failed: {e}");
            (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": "서버 오류" }))).into_response()
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConfirmOnlyRequest {
    pub confirm: bool,
}

pub async fn post_me_delete_request(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Json(payload): Json<ConfirmOnlyRequest>,
) -> Response {
    let sess = match require_gated_api_session(&state, &ctx, &headers, "POST /api/me/delete-request", true).await {
        Ok(s) => s,
        Err(res) => return res,
    };
    if !payload.confirm {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "요청 값이 올바르지 않습니다" })),
        )
            .into_response();
    }
    if !sess.reauth_fresh {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({
                "error": "계정 탈퇴를 요청하려면 비밀번호를 다시 확인해야 합니다",
                "next": "reauth",
            })),
        )
            .into_response();
    }

    if let Ok(Some(_)) = state.db.get_open_deletion_request(sess.user.id).await {
        return (
            StatusCode::CONFLICT,
            Json(json!({ "error": "이미 탈퇴 요청을 접수했습니다" })),
        )
            .into_response();
    }

    let other_admins = state
        .db
        .count_other_active_admins(sess.user.id)
        .await
        .unwrap_or(0);
    let is_active_admin = sess.real_role == "Admin"
        && sess.user.is_active
        && sess.user.expires_at.is_none_or(|t: DateTime<Utc>| t > Utc::now());
    if let UserChangeDecision::Deny(reason) = decide_user_change(
        sess.user.id,
        sess.user.id,
        None,
        Some(false),
        other_admins + i64::from(is_active_admin),
        is_active_admin,
    ) {
        // Admin cannot deactivate self via delete-request if sole/self rule applies when role == Admin
        let msg = if reason == "last_active_admin" || is_active_admin {
            "마지막 활성 관리자 계정은 바로 탈퇴할 수 없습니다. 다른 관리자를 먼저 지정하세요"
        } else {
            "자기 자신의 계정은 관리자가 처리해야 합니다"
        };
        if is_active_admin {
            return (StatusCode::BAD_REQUEST, Json(json!({ "error": msg }))).into_response();
        }
    }

    match state.db.create_deletion_request(sess.user.id).await {
        Ok(req) => {
            let _ = state
                .db
                .insert_audit_log(
                    &AuditInput {
                        request_id: ctx.request_id,
                        actor_id: Some(sess.user.id),
                        actor_name: Some(&sess.user.username),
                        actor_role: Some(&sess.real_role),
                        action: "account.delete_request",
                        target_type: Some("user"),
                        target_id: Some(sess.user.id),
                        target_name: Some(&sess.user.username),
                        access_level: None,
                        result: "allow",
                        reason: None,
                        ip: ctx.client_ip.as_deref(),
                        user_agent: ctx.user_agent.as_deref(),
                        detail: None,
                        summary: "계정 탈퇴 요청 접수",
                    },
                    &state.config.audit_log_file,
                )
                .await;
            (StatusCode::CREATED, Json(json!({ "request": req }))).into_response()
        }
        Err(e) => {
            if moa_db::is_unique_violation(&e) {
                (
                    StatusCode::CONFLICT,
                    Json(json!({ "error": "이미 탈퇴 요청을 접수했습니다" })),
                )
                    .into_response()
            } else {
                tracing::error!("create deletion request failed: {e}");
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({ "error": "서버 오류" })),
                )
                    .into_response()
            }
        }
    }
}

pub async fn get_admin_deletion_requests(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let _sess = match require_admin_sudo(
        &state,
        &ctx,
        &headers,
        "role:Admin",
        "GET /api/admin/deletion-requests",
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

    match state.db.list_deletion_requests_for_admin().await {
        Ok(requests) => (
            StatusCode::OK,
            Json(json!({ "requests": requests, "purge_days": 30 })),
        )
            .into_response(),
        Err(e) => {
            tracing::error!("list deletion requests failed: {e}");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": "서버 오류" })),
            )
                .into_response()
        }
    }
}

pub async fn post_admin_deletion_process(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<i64>,
    Json(payload): Json<ConfirmOnlyRequest>,
) -> Response {
    let sess = match require_admin_sudo(
        &state,
        &ctx,
        &headers,
        "role:Admin",
        "POST /api/admin/deletion-requests/{id}",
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

    if id < 1 || !payload.confirm {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "요청 값이 올바르지 않습니다" })),
        )
            .into_response();
    }

    let mut rand_bytes = [0u8; 32];
    OsRng.fill_bytes(&mut rand_bytes);
    let unreachable_pw = hex::encode(rand_bytes);
    let Ok(unreachable_hash) = hash_argon2id_password(&unreachable_pw) else {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": "서버 오류" })),
        )
            .into_response();
    };

    match state
        .db
        .process_deletion_request(id, sess.user.id, &unreachable_hash)
        .await
    {
        Ok(ProcessDeletionOutcome::NotFound) => (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "대상을 찾을 수 없습니다" })),
        )
            .into_response(),
        Ok(ProcessDeletionOutcome::NotPending { user_id, username }) => {
            let _ = state
                .db
                .insert_audit_log(
                    &AuditInput {
                        request_id: ctx.request_id,
                        actor_id: Some(sess.user.id),
                        actor_name: Some(&sess.user.username),
                        actor_role: Some(&sess.user.role),
                        action: "account.delete_process",
                        target_type: Some("user"),
                        target_id: Some(user_id),
                        target_name: Some(&username),
                        access_level: None,
                        result: "deny",
                        reason: Some("not_pending"),
                        ip: ctx.client_ip.as_deref(),
                        user_agent: ctx.user_agent.as_deref(),
                        detail: None,
                        summary: "탈퇴 요청 처리 거부(이미 처리됨)",
                    },
                    &state.config.audit_log_file,
                )
                .await;
            (
                StatusCode::CONFLICT,
                Json(json!({ "error": "이미 처리한 탈퇴 요청입니다." })),
            )
                .into_response()
        }
        Ok(ProcessDeletionOutcome::Denied {
            user_id,
            username,
            reason,
        }) => {
            let _ = state
                .db
                .insert_audit_log(
                    &AuditInput {
                        request_id: ctx.request_id,
                        actor_id: Some(sess.user.id),
                        actor_name: Some(&sess.user.username),
                        actor_role: Some(&sess.user.role),
                        action: "account.delete_process",
                        target_type: Some("user"),
                        target_id: Some(user_id),
                        target_name: Some(&username),
                        access_level: None,
                        result: "deny",
                        reason: Some(reason),
                        ip: ctx.client_ip.as_deref(),
                        user_agent: ctx.user_agent.as_deref(),
                        detail: None,
                        summary: "탈퇴 요청 처리 거부",
                    },
                    &state.config.audit_log_file,
                )
                .await;
            let msg = if reason == "self_demote_or_disable" {
                "자기 자신의 계정은 비활성화할 수 없습니다"
            } else {
                "마지막 활성 관리자는 비활성화할 수 없습니다"
            };
            (StatusCode::BAD_REQUEST, Json(json!({ "error": msg }))).into_response()
        }
        Ok(ProcessDeletionOutcome::Processed {
            request,
            target_user_id,
            target_username,
            sessions_revoked,
            device_keys_revoked,
            program_keys_revoked,
        }) => {
            let detail = json!({
                "request_no": id,
                "sessions_revoked": sessions_revoked,
                "device_keys_revoked": device_keys_revoked,
                "program_keys_revoked": program_keys_revoked,
                "purge_after_days": 30,
            });
            let _ = state
                .db
                .insert_audit_log(
                    &AuditInput {
                        request_id: ctx.request_id,
                        actor_id: Some(sess.user.id),
                        actor_name: Some(&sess.user.username),
                        actor_role: Some(&sess.user.role),
                        action: "account.delete_process",
                        target_type: Some("user"),
                        target_id: Some(target_user_id),
                        target_name: Some(&target_username),
                        access_level: None,
                        result: "allow",
                        reason: None,
                        ip: ctx.client_ip.as_deref(),
                        user_agent: ctx.user_agent.as_deref(),
                        detail: Some(&detail),
                        summary: "계정 탈퇴 요청 처리(비활성화 · 30일 유예 시작)",
                    },
                    &state.config.audit_log_file,
                )
                .await;
            (StatusCode::OK, Json(json!({ "request": request }))).into_response()
        }
        Err(e) => {
            tracing::error!("process deletion request failed: {e}");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": "서버 오류" })),
            )
                .into_response()
        }
    }
}

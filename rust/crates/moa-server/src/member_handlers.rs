use std::collections::HashMap;

use axum::extract::{Extension, Path as AxumPath, Query, State};
use axum::http::header::{COOKIE, RETRY_AFTER, SET_COOKIE};
use axum::http::{HeaderMap, HeaderValue, StatusCode, Uri};
use axum::response::{IntoResponse, Json, Response};
use moa_core::authz::next_forced_step;
use moa_core::security::{
    constant_time_eq, hash_argon2id_password, sha256_hex, validate_username, MAX_PASSWORD_BYTES,
    MIN_PASSWORD_CHARS,
};
use moa_db::audit::AuditInput;
use moa_db::p3::{
    DecideInviteRequestOutcome, InviteRequestCreateOutcome, InviteRequestStatusOutcome,
    RegisterMemberOutcome,
};
use rand::rngs::OsRng;
use rand::RngCore;
use serde_json::{json, Value};

use crate::middleware::{
    append_session_cookies, check_consent_gate, check_forced_gate, parse_design_prefs,
    redirect_found, require_admin_sudo, resolve_session_with_ip, RequestContext,
};
use crate::router::{no_store_html, to_page_user, AppState};
use moa_web::assets::load_legal_docs_config;
use moa_web::p3_pages::{
    render_invite_request_page, render_invite_request_status_page, render_member_join_page,
    render_member_welcome_page,
};

const JOIN_CSRF_COOKIE: &str = "__Host-moa_join";

fn json_err(status: StatusCode, msg: &'static str) -> Response {
    (status, Json(json!({ "error": msg }))).into_response()
}

fn rate_limited_response(retry_after: &'static str, msg: &'static str) -> Response {
    let mut res = (StatusCode::TOO_MANY_REQUESTS, Json(json!({ "error": msg }))).into_response();
    res.headers_mut()
        .insert(RETRY_AFTER, HeaderValue::from_static(retry_after));
    res
}

fn is_hex_64(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn random_hex_32() -> String {
    let mut buf = [0u8; 32];
    OsRng.fill_bytes(&mut buf);
    hex::encode(buf)
}

fn cookie_value(headers: &HeaderMap, name: &str) -> Option<String> {
    let raw = headers.get(COOKIE)?.to_str().ok()?;
    raw.split(';').find_map(|pair| {
        let (k, v) = pair.trim().split_once('=')?;
        (k.trim() == name).then(|| v.trim().to_string())
    })
}

fn ensure_join_csrf(headers: &HeaderMap, is_https: bool) -> (String, Option<String>) {
    if let Some(existing) = cookie_value(headers, JOIN_CSRF_COOKIE) {
        if is_hex_64(&existing) {
            return (existing, None);
        }
    }
    let fresh = random_hex_32();
    let secure_part = if is_https { "; Secure" } else { "" };
    let hdr = format!("{JOIN_CSRF_COOKIE}={fresh}; Path=/; Max-Age=3600{secure_part}; HttpOnly; SameSite=Strict");
    (fresh, Some(hdr))
}

fn verify_join_csrf(headers: &HeaderMap) -> Result<(), Response> {
    let cookie = cookie_value(headers, JOIN_CSRF_COOKIE);
    let header = headers
        .get("x-join-csrf")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    match (cookie, header) {
        (Some(c), Some(h)) if is_hex_64(&c) && constant_time_eq(&c, &h) => Ok(()),
        _ => Err(json_err(
            StatusCode::FORBIDDEN,
            "가입 화면을 새로 열고 다시 시도해 주세요.",
        )),
    }
}

fn clean_invite_field(v: Option<&Value>, max_chars: usize, allow_newlines: bool) -> Option<String> {
    let s = v?.as_str()?.replace("\r\n", "\n");
    let bad_ctrl = if allow_newlines {
        s.chars().any(|c| c.is_control() && c != '\n')
    } else {
        s.chars().any(|c| c.is_control())
    };
    if bad_ctrl {
        return None;
    }
    let trimmed = s.trim();
    if trimmed.is_empty() || trimmed.chars().count() > max_chars {
        return None;
    }
    Some(trimmed.to_string())
}

// ─── Public Onboarding & Invite Request Pages ────────────────────────────────

pub async fn join_page(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    if resolve_session_with_ip(&state, &headers, ctx.client_ip.as_deref())
        .await
        .is_some()
    {
        return redirect_found("/tbox/welcome");
    }
    let prefs = parse_design_prefs(&headers, false);
    let (token, set_hdr) = ensure_join_csrf(&headers, state.config.is_https());
    let mut res = no_store_html(
        StatusCode::OK,
        render_member_join_page(&state.config.public_assets_dir, &prefs, &token),
    );
    if let Some(hv_str) = set_hdr {
        if let Ok(hv) = HeaderValue::from_str(&hv_str) {
            res.headers_mut().append(SET_COOKIE, hv);
        }
    }
    res
}

pub async fn request_invite_page(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    if resolve_session_with_ip(&state, &headers, ctx.client_ip.as_deref())
        .await
        .is_some()
    {
        return redirect_found("/");
    }
    let prefs = parse_design_prefs(&headers, false);
    let (token, set_hdr) = ensure_join_csrf(&headers, state.config.is_https());
    let mut res = no_store_html(
        StatusCode::OK,
        render_invite_request_page(&state.config.public_assets_dir, &prefs, &token),
    );
    if let Some(hv_str) = set_hdr {
        if let Ok(hv) = HeaderValue::from_str(&hv_str) {
            res.headers_mut().append(SET_COOKIE, hv);
        }
    }
    res
}

pub async fn request_invite_status_page(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    if resolve_session_with_ip(&state, &headers, ctx.client_ip.as_deref())
        .await
        .is_some()
    {
        return redirect_found("/");
    }
    let prefs = parse_design_prefs(&headers, false);
    let (token, set_hdr) = ensure_join_csrf(&headers, state.config.is_https());
    let mut res = no_store_html(
        StatusCode::OK,
        render_invite_request_status_page(&state.config.public_assets_dir, &prefs, &token),
    );
    if let Some(hv_str) = set_hdr {
        if let Ok(hv) = HeaderValue::from_str(&hv_str) {
            res.headers_mut().append(SET_COOKIE, hv);
        }
    }
    res
}

pub async fn welcome_page(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    uri: Uri,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let Some(sess) = resolve_session_with_ip(&state, &headers, ctx.client_ip.as_deref()).await else {
        return redirect_found("/tbox/login?to=%2Ftbox%2Fwelcome");
    };
    if let Some(blocked) = check_forced_gate(&state, &ctx, &sess, "GET /welcome", true, false).await {
        return blocked;
    }
    if let Some(blocked) = check_consent_gate(
        &state,
        &ctx,
        &sess,
        "GET /welcome",
        true,
        uri.path_and_query().map(|pq| pq.as_str()),
    )
    .await
    {
        return blocked;
    }
    let prefs = parse_design_prefs(&headers, sess.user.high_contrast);
    let pc_section = q.get("section").map(String::as_str) == Some("pc-assistant");
    let installer = if pc_section {
        None
    } else {
        state.db.get_buddy_download_url().await.ok().flatten()
    };
    let html = render_member_welcome_page(
        &state.config.public_assets_dir,
        &prefs,
        &to_page_user(&sess.user),
        sess.user.id,
        sess.acting,
        &state.config.app_url,
        installer.as_deref(),
        pc_section,
    );
    no_store_html(StatusCode::OK, html)
}

// ─── Public Registration & Invite Requests APIs ──────────────────────────────

pub async fn post_register(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    if let Err(res) = verify_join_csrf(&headers) {
        return res;
    }
    if resolve_session_with_ip(&state, &headers, ctx.client_ip.as_deref())
        .await
        .is_some()
    {
        return json_err(StatusCode::CONFLICT, "이미 로그인되어 있습니다.");
    }
    let ip_key = ctx.client_ip.as_deref().unwrap_or("unknown");
    if state.db.hit_member_rate_limit("join", ip_key).await.unwrap_or(0) > 10 {
        return rate_limited_response("60", "요청이 많습니다. 1분 뒤 다시 시도해 주세요.");
    }

    let Some(obj) = body.as_object() else {
        return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다");
    };
    for k in obj.keys() {
        if !matches!(
            k.as_str(),
            "invite" | "username" | "display_name" | "password" | "agree_terms" | "age14"
        ) {
            return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다");
        }
    }
    if obj.get("agree_terms").and_then(Value::as_bool) != Some(true)
        || obj.get("age14").and_then(Value::as_bool) != Some(true)
    {
        return json_err(
            StatusCode::BAD_REQUEST,
            "이용약관 동의와 만 14세 이상 확인이 필요합니다.",
        );
    }
    let Some(code) = obj.get("invite").and_then(Value::as_str).filter(|s| is_hex_64(s)) else {
        return json_err(StatusCode::BAD_REQUEST, "초대 링크를 다시 확인해 주세요.");
    };
    let Some(username) = obj.get("username").and_then(Value::as_str).filter(|u| validate_username(u)) else {
        return json_err(
            StatusCode::BAD_REQUEST,
            "아이디는 영문 소문자·숫자·_ . - 만 3~64자로 입력하세요",
        );
    };
    if username.starts_with("deleted-") {
        return json_err(
            StatusCode::BAD_REQUEST,
            "탈퇴한 계정 전용 접두(deleted-)로 시작하는 아이디는 쓸 수 없습니다 — 다른 아이디로 정해 주세요",
        );
    }
    let Some(display_name) = clean_invite_field(obj.get("display_name"), 40, false) else {
        return json_err(StatusCode::BAD_REQUEST, "이름은 1~40자로 입력해 주세요.");
    };
    let Some(password) = obj.get("password").and_then(Value::as_str) else {
        return json_err(StatusCode::BAD_REQUEST, "비밀번호는 10자 이상으로 정해 주세요.");
    };
    if password.len() > MAX_PASSWORD_BYTES || password.chars().count() < MIN_PASSWORD_CHARS {
        return json_err(StatusCode::BAD_REQUEST, "비밀번호는 10자 이상으로 정해 주세요.");
    }

    let code_hash = sha256_hex(code.as_bytes());
    if !matches!(state.db.check_member_invite_usable(&code_hash).await, Ok(true)) {
        return json_err(
            StatusCode::GONE,
            "초대가 만료되었거나 사용할 수 없습니다. 새 초대 링크를 받아 주세요.",
        );
    }
    if !matches!(state.db.is_username_available(username).await, Ok(true)) {
        return json_err(
            StatusCode::CONFLICT,
            "사용할 수 없는 아이디입니다. 다른 아이디를 정해 주세요.",
        );
    }

    let Ok(pw_hash) = hash_argon2id_password(password) else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    };
    let legal = load_legal_docs_config(&state.config.repo_root);
    let outcome = match state
        .db
        .register_invited_member_tx(
            &code_hash,
            username,
            &display_name,
            &pw_hash,
            &legal.versions,
            ctx.client_ip.as_deref(),
        )
        .await
    {
        Ok(o) => o,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let (uid, team_id) = match outcome {
        RegisterMemberOutcome::InviteInvalid => {
            return json_err(
                StatusCode::GONE,
                "초대가 만료되었거나 사용할 수 없습니다. 새 초대 링크를 받아 주세요.",
            );
        }
        RegisterMemberOutcome::UsernameTaken => {
            return json_err(
                StatusCode::CONFLICT,
                "사용할 수 없는 아이디입니다. 다른 아이디를 정해 주세요.",
            );
        }
        RegisterMemberOutcome::Registered { user_id, team_id } => (user_id, team_id),
    };

    let detail = json!({
        "target_role": "Employee",
        "target_team": team_id,
        "reason_text": "초대 링크로 본인 가입",
        "display_name_set": true,
    });
    let _ = state
        .db
        .insert_audit_log(
            &AuditInput {
                request_id: ctx.request_id,
                actor_id: Some(uid),
                actor_name: Some(username),
                actor_role: Some("Employee"),
                action: "user.create",
                target_type: Some("user"),
                target_id: Some(uid),
                target_name: Some(username),
                access_level: None,
                result: "allow",
                reason: None,
                ip: ctx.client_ip.as_deref(),
                user_agent: ctx.user_agent.as_deref(),
                detail: Some(&detail),
                summary: "초대 링크로 본인 가입",
            },
            &state.config.audit_log_file,
        )
        .await;

    let raw_token = random_hex_32();
    let sess_hash = sha256_hex(raw_token.as_bytes());
    if state
        .db
        .create_session(
            &sess_hash,
            uid,
            state.config.session_max_hours,
            ctx.client_ip.as_deref(),
            ctx.user_agent.as_deref(),
        )
        .await
        .is_err()
    {
        return (
            StatusCode::CREATED,
            Json(json!({ "ok": true, "next": "login", "redirect": "/tbox/login" })),
        )
            .into_response();
    }

    let next_step = next_forced_step("Employee", false, false, false);
    let redirect = if next_step.is_none() { "/" } else { "/tbox/welcome" };
    let mut res = (
        StatusCode::CREATED,
        Json(json!({ "ok": true, "next": next_step, "redirect": redirect })),
    )
        .into_response();
    append_session_cookies(res.headers_mut(), &raw_token, state.config.is_https());
    res
}

pub async fn post_invite_requests(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    if let Err(res) = verify_join_csrf(&headers) {
        return res;
    }
    if resolve_session_with_ip(&state, &headers, ctx.client_ip.as_deref())
        .await
        .is_some()
    {
        return json_err(StatusCode::CONFLICT, "이미 로그인되어 있습니다.");
    }
    let Some(obj) = body.as_object() else {
        return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다");
    };
    for k in obj.keys() {
        if !matches!(k.as_str(), "name" | "org" | "reason" | "agree" | "website") {
            return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다");
        }
    }
    let Some(name) = clean_invite_field(obj.get("name"), 40, false) else {
        return json_err(StatusCode::BAD_REQUEST, "이름은 1~40자로 입력해 주세요.");
    };
    let Some(org) = clean_invite_field(obj.get("org"), 80, false) else {
        return json_err(StatusCode::BAD_REQUEST, "소속은 1~80자로 입력해 주세요.");
    };
    let Some(reason) = clean_invite_field(obj.get("reason"), 500, true) else {
        return json_err(StatusCode::BAD_REQUEST, "쓰려는 이유는 1~500자로 입력해 주세요.");
    };
    if obj.get("agree").and_then(Value::as_bool) != Some(true) {
        return json_err(
            StatusCode::BAD_REQUEST,
            "개인정보 처리방침(초대 요청 항목)을 확인해 주세요.",
        );
    }
    let website = match obj.get("website") {
        None => "",
        Some(v) => match v.as_str() {
            Some(s) => s,
            None => return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다"),
        },
    };
    let trapped = !website.trim().is_empty();

    let code = random_hex_32();
    let status_hash = sha256_hex(code.as_bytes());
    let status_path = format!("/tbox/request-invite/status#code={code}");

    match state
        .db
        .create_invite_request_tx(
            ctx.client_ip.as_deref(),
            &name,
            &org,
            &reason,
            &status_hash,
            trapped,
        )
        .await
    {
        Ok(InviteRequestCreateOutcome::RateLimited { retry_1h }) => {
            let det = json!({ "window": if retry_1h { "1 hour" } else { "24 hours" } });
            let _ = state
                .db
                .insert_audit_log(
                    &AuditInput {
                        request_id: ctx.request_id,
                        actor_id: None,
                        actor_name: None,
                        actor_role: None,
                        action: "invite_request.create",
                        target_type: Some("system"),
                        target_id: None,
                        target_name: None,
                        access_level: None,
                        result: "deny",
                        reason: Some("rate_limited"),
                        ip: ctx.client_ip.as_deref(),
                        user_agent: ctx.user_agent.as_deref(),
                        detail: Some(&det),
                        summary: "초대 요청 속도 제한",
                    },
                    &state.config.audit_log_file,
                )
                .await;
            rate_limited_response("3600", "요청이 많습니다. 나중에 다시 시도해 주세요.")
        }
        Ok(InviteRequestCreateOutcome::TooManyOpen) => {
            let _ = state
                .db
                .insert_audit_log(
                    &AuditInput {
                        request_id: ctx.request_id,
                        actor_id: None,
                        actor_name: None,
                        actor_role: None,
                        action: "invite_request.create",
                        target_type: Some("system"),
                        target_id: None,
                        target_name: None,
                        access_level: None,
                        result: "deny",
                        reason: Some("too_many_open"),
                        ip: ctx.client_ip.as_deref(),
                        user_agent: ctx.user_agent.as_deref(),
                        detail: None,
                        summary: "초대 요청 대기 상한 초과",
                    },
                    &state.config.audit_log_file,
                )
                .await;
            let mut res = json_err(
                StatusCode::SERVICE_UNAVAILABLE,
                "지금은 요청이 많아 받을 수 없어요. 잠시 뒤에 다시 시도해 주세요.",
            );
            res.headers_mut()
                .insert(RETRY_AFTER, HeaderValue::from_static("3600"));
            res
        }
        Ok(InviteRequestCreateOutcome::Honeypot) => {
            let _ = state
                .db
                .insert_audit_log(
                    &AuditInput {
                        request_id: ctx.request_id,
                        actor_id: None,
                        actor_name: None,
                        actor_role: None,
                        action: "invite_request.create",
                        target_type: Some("system"),
                        target_id: None,
                        target_name: None,
                        access_level: None,
                        result: "deny",
                        reason: Some("honeypot"),
                        ip: ctx.client_ip.as_deref(),
                        user_agent: ctx.user_agent.as_deref(),
                        detail: None,
                        summary: "초대 요청 봇 차단",
                    },
                    &state.config.audit_log_file,
                )
                .await;
            (StatusCode::CREATED, Json(json!({ "status_path": status_path }))).into_response()
        }
        Ok(InviteRequestCreateOutcome::Created { id }) => {
            let tname = format!("초대 요청 #{id}");
            let _ = state
                .db
                .insert_audit_log(
                    &AuditInput {
                        request_id: ctx.request_id,
                        actor_id: None,
                        actor_name: None,
                        actor_role: None,
                        action: "invite_request.create",
                        target_type: Some("system"),
                        target_id: Some(id),
                        target_name: Some(&tname),
                        access_level: None,
                        result: "allow",
                        reason: None,
                        ip: ctx.client_ip.as_deref(),
                        user_agent: ctx.user_agent.as_deref(),
                        detail: None,
                        summary: "초대 요청 접수",
                    },
                    &state.config.audit_log_file,
                )
                .await;
            (StatusCode::CREATED, Json(json!({ "status_path": status_path }))).into_response()
        }
        Err(_) => json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    }
}

pub async fn post_invite_requests_status(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    if let Err(res) = verify_join_csrf(&headers) {
        return res;
    }
    let ip_key = ctx.client_ip.as_deref().unwrap_or("unknown");
    if state
        .db
        .hit_member_rate_limit("invite-request-status", ip_key)
        .await
        .unwrap_or(0)
        > 20
    {
        return rate_limited_response("60", "요청이 많습니다. 1분 뒤 다시 시도해 주세요.");
    }
    let Some(obj) = body.as_object() else {
        return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다");
    };
    let valid_keys = match obj.len() {
        1 => obj.contains_key("code"),
        2 => obj.contains_key("code") && obj.get("issue").and_then(Value::as_bool) == Some(true),
        _ => false,
    };
    if !valid_keys {
        return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다");
    }
    let issue = obj.get("issue").and_then(Value::as_bool) == Some(true);
    let Some(code) = obj.get("code").and_then(Value::as_str).filter(|c| is_hex_64(c)) else {
        return json_err(StatusCode::NOT_FOUND, "요청 확인 주소가 올바르지 않아요.");
    };
    let status_hash = sha256_hex(code.as_bytes());
    let fresh_inv_code = if issue { Some(random_hex_32()) } else { None };
    let fresh_inv_hash = fresh_inv_code.as_deref().map(|c| sha256_hex(c.as_bytes()));

    match state
        .db
        .check_or_issue_invite_request_status_tx(&status_hash, issue, fresh_inv_hash.as_deref())
        .await
    {
        Ok(InviteRequestStatusOutcome::NotFound) => {
            json_err(StatusCode::NOT_FOUND, "요청 확인 주소가 올바르지 않아요.")
        }
        Ok(InviteRequestStatusOutcome::Open) => {
            (StatusCode::OK, Json(json!({ "status": "open" }))).into_response()
        }
        Ok(InviteRequestStatusOutcome::Rejected) => {
            (StatusCode::OK, Json(json!({ "status": "rejected" }))).into_response()
        }
        Ok(InviteRequestStatusOutcome::Joined) => {
            (StatusCode::OK, Json(json!({ "status": "joined" }))).into_response()
        }
        Ok(InviteRequestStatusOutcome::ApprovedPreview { issued }) => (
            StatusCode::OK,
            Json(json!({ "status": "approved", "issued": issued })),
        )
            .into_response(),
        Ok(InviteRequestStatusOutcome::IssueLimitReached { id }) => {
            let tname = format!("초대 요청 #{id}");
            let _ = state
                .db
                .insert_audit_log(
                    &AuditInput {
                        request_id: ctx.request_id,
                        actor_id: None,
                        actor_name: None,
                        actor_role: None,
                        action: "invite_request.issue",
                        target_type: Some("system"),
                        target_id: Some(id),
                        target_name: Some(&tname),
                        access_level: None,
                        result: "deny",
                        reason: Some("issue_limit"),
                        ip: ctx.client_ip.as_deref(),
                        user_agent: ctx.user_agent.as_deref(),
                        detail: None,
                        summary: "초대 링크 발급 한도 초과",
                    },
                    &state.config.audit_log_file,
                )
                .await;
            json_err(
                StatusCode::CONFLICT,
                "초대 링크를 이미 세 번 받았어요 — 관리자에게 문의해 주세요.",
            )
        }
        Ok(InviteRequestStatusOutcome::TeamInactive) => json_err(
            StatusCode::CONFLICT,
            "초대할 팀을 지금 쓸 수 없어요 — 관리자에게 문의해 주세요.",
        ),
        Ok(InviteRequestStatusOutcome::Issued {
            request_id,
            invite_id,
            issued_count,
            revoked_previous,
            team_id,
        }) => {
            let tname = format!("초대 요청 #{request_id}");
            let det = json!({
                "invite_id": invite_id,
                "issued_count": issued_count,
                "revoked_previous": revoked_previous,
                "target_team": team_id,
            });
            let _ = state
                .db
                .insert_audit_log(
                    &AuditInput {
                        request_id: ctx.request_id,
                        actor_id: None,
                        actor_name: None,
                        actor_role: None,
                        action: "invite_request.issue",
                        target_type: Some("system"),
                        target_id: Some(request_id),
                        target_name: Some(&tname),
                        access_level: None,
                        result: "allow",
                        reason: None,
                        ip: ctx.client_ip.as_deref(),
                        user_agent: ctx.user_agent.as_deref(),
                        detail: Some(&det),
                        summary: "승인된 초대 요청 링크 발급",
                    },
                    &state.config.audit_log_file,
                )
                .await;
            let invite_path = format!("/tbox/join#invite={}", fresh_inv_code.unwrap_or_default());
            (
                StatusCode::OK,
                Json(json!({ "status": "approved", "invite_path": invite_path })),
            )
                .into_response()
        }
        Err(_) => json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    }
}

// ─── Admin (`user.manage` + sudo reauth) Invites & Requests APIs ──────────────

pub async fn get_invites(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    if let Err(res) = require_admin_sudo(
        &state,
        &ctx,
        &headers,
        "user.manage",
        "GET /api/invites",
        false,
        None,
        None,
        false,
    )
    .await
    {
        return res;
    }
    let invites = state.db.list_member_invites().await.unwrap_or_default();
    let buddy = state.db.get_buddy_download_url().await.ok().flatten();
    (
        StatusCode::OK,
        Json(json!({ "invites": invites, "buddy_download_url": buddy })),
    )
        .into_response()
}

pub async fn post_invites(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    let sess = match require_admin_sudo(
        &state,
        &ctx,
        &headers,
        "user.manage",
        "POST /api/invites",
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
    let Some(obj) = body.as_object() else {
        return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다");
    };
    for k in obj.keys() {
        if !matches!(k.as_str(), "label" | "team_id" | "max_uses" | "days") {
            return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다");
        }
    }
    let Some(label) = clean_invite_field(obj.get("label"), 80, false) else {
        return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다");
    };
    let team_id = match obj.get("team_id") {
        None | Some(Value::Null) => None,
        Some(v) => match v.as_i64() {
            Some(tid) if tid >= 1 => Some(tid),
            _ => return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다"),
        },
    };
    let uses = match obj.get("max_uses") {
        None => 1i64,
        Some(v) => v.as_i64().unwrap_or(-1),
    };
    let days = match obj.get("days") {
        None => 7i64,
        Some(v) => v.as_i64().unwrap_or(-1),
    };
    if !(1..=100).contains(&uses) || !(1..=30).contains(&days) {
        return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다");
    }
    if !matches!(state.db.is_active_team(team_id).await, Ok(true)) {
        return json_err(StatusCode::BAD_REQUEST, "활성 팀을 골라 주세요.");
    }
    if state
        .db
        .hit_member_rate_limit("invite", &sess.user.id.to_string())
        .await
        .unwrap_or(0)
        > 10
    {
        return rate_limited_response("60", "요청이 많습니다. 1분 뒤 다시 시도해 주세요.");
    }

    let code = random_hex_32();
    let code_hash = sha256_hex(code.as_bytes());
    let Ok((inv_id, expires_at)) = state
        .db
        .issue_member_invite(sess.user.id, &label, team_id, uses as i32, days as i32, &code_hash)
        .await
    else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    };

    let det = json!({ "reason_text": label, "target_team": team_id });
    let _ = state
        .db
        .insert_audit_log(
            &AuditInput {
                request_id: ctx.request_id,
                actor_id: Some(sess.user.id),
                actor_name: Some(&sess.user.username),
                actor_role: Some(&sess.user.role),
                action: "member.invite.create",
                target_type: Some("system"),
                target_id: Some(inv_id),
                target_name: Some("member_invite"),
                access_level: None,
                result: "allow",
                reason: None,
                ip: ctx.client_ip.as_deref(),
                user_agent: ctx.user_agent.as_deref(),
                detail: Some(&det),
                summary: "가입 초대 링크 발급",
            },
            &state.config.audit_log_file,
        )
        .await;

    (
        StatusCode::CREATED,
        Json(json!({
            "id": inv_id,
            "path": format!("/tbox/join#invite={code}"),
            "expires_at": expires_at.to_rfc3339(),
        })),
    )
        .into_response()
}

pub async fn delete_invite(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(inv_id): AxumPath<i64>,
) -> Response {
    let sess = match require_admin_sudo(
        &state,
        &ctx,
        &headers,
        "user.manage",
        "DELETE /api/invites/{num}",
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
    let _ = state.db.revoke_member_invite(inv_id).await;
    let _ = state
        .db
        .insert_audit_log(
            &AuditInput {
                request_id: ctx.request_id,
                actor_id: Some(sess.user.id),
                actor_name: Some(&sess.user.username),
                actor_role: Some(&sess.user.role),
                action: "member.invite.revoke",
                target_type: Some("system"),
                target_id: Some(inv_id),
                target_name: Some("member_invite"),
                access_level: None,
                result: "allow",
                reason: None,
                ip: ctx.client_ip.as_deref(),
                user_agent: ctx.user_agent.as_deref(),
                detail: None,
                summary: "가입 초대 링크 회수",
            },
            &state.config.audit_log_file,
        )
        .await;
    (StatusCode::OK, Json(json!({ "ok": true }))).into_response()
}

pub async fn get_invite_requests(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    if let Err(res) = require_admin_sudo(
        &state,
        &ctx,
        &headers,
        "user.manage",
        "GET /api/invite-requests",
        false,
        None,
        None,
        false,
    )
    .await
    {
        return res;
    }
    match state.db.list_invite_requests().await {
        Ok((requests, open_count)) => (
            StatusCode::OK,
            Json(json!({ "requests": requests, "open_count": open_count })),
        )
            .into_response(),
        Err(_) => json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    }
}

pub async fn post_invite_request_decide(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(req_id): AxumPath<i64>,
    Json(body): Json<Value>,
) -> Response {
    let sess = match require_admin_sudo(
        &state,
        &ctx,
        &headers,
        "user.manage",
        "POST /api/invite-requests/{num}/decide",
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
    let Some(obj) = body.as_object() else {
        return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다");
    };
    for k in obj.keys() {
        if !matches!(k.as_str(), "action" | "team_id" | "note") {
            return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다");
        }
    }
    let Some(action @ ("approve" | "reject")) = obj.get("action").and_then(Value::as_str) else {
        return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다");
    };
    let team_id = match obj.get("team_id") {
        None | Some(Value::Null) => None,
        Some(v) => match v.as_i64() {
            Some(tid) if tid >= 1 && action == "approve" => Some(tid),
            _ => return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다"),
        },
    };
    let note = match obj.get("note") {
        None | Some(Value::Null) => None,
        Some(v) => {
            let Some(s) = v.as_str() else {
                return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다");
            };
            let norm = s.replace("\r\n", "\n");
            let bad = norm.chars().any(|c| c.is_control() && c != '\n');
            let trimmed = norm.trim();
            if bad || trimmed.chars().count() > 300 {
                return json_err(StatusCode::BAD_REQUEST, "메모는 300자까지 쓸 수 있어요.");
            }
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_string())
            }
        }
    };
    if !matches!(state.db.is_active_team(team_id).await, Ok(true)) {
        return json_err(StatusCode::BAD_REQUEST, "활성 팀을 골라 주세요.");
    }

    match state
        .db
        .decide_invite_request_tx(req_id, action == "approve", team_id, note.as_deref(), sess.user.id)
        .await
    {
        Ok(DecideInviteRequestOutcome::NotFound) => {
            json_err(StatusCode::NOT_FOUND, "초대 요청을 찾을 수 없습니다.")
        }
        Ok(DecideInviteRequestOutcome::AlreadyDecided) => {
            json_err(StatusCode::CONFLICT, "이미 처리한 초대 요청입니다.")
        }
        Ok(DecideInviteRequestOutcome::Decided { status }) => {
            let tname = format!("초대 요청 #{req_id}");
            let det = json!({
                "decision": action,
                "target_team": team_id,
                "note_set": note.is_some(),
            });
            let _ = state
                .db
                .insert_audit_log(
                    &AuditInput {
                        request_id: ctx.request_id,
                        actor_id: Some(sess.user.id),
                        actor_name: Some(&sess.user.username),
                        actor_role: Some(&sess.user.role),
                        action: "invite_request.decide",
                        target_type: Some("system"),
                        target_id: Some(req_id),
                        target_name: Some(&tname),
                        access_level: None,
                        result: "allow",
                        reason: None,
                        ip: ctx.client_ip.as_deref(),
                        user_agent: ctx.user_agent.as_deref(),
                        detail: Some(&det),
                        summary: "초대 요청 처리",
                    },
                    &state.config.audit_log_file,
                )
                .await;
            (StatusCode::OK, Json(json!({ "ok": true, "status": status }))).into_response()
        }
        Err(_) => json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    }
}

pub async fn post_member_installer(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    let sess = match require_admin_sudo(
        &state,
        &ctx,
        &headers,
        "user.manage",
        "POST /api/member-installer",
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
    let Some(obj) = body.as_object() else {
        return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다");
    };
    if obj.len() != 1 || !obj.contains_key("url") {
        return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다");
    }
    let Some(raw) = obj.get("url").and_then(Value::as_str) else {
        return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다");
    };
    if raw.len() > 2000 {
        return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다");
    }
    let url = raw.trim();
    if !url.is_empty() {
        let bad_chars = url.bytes().any(|b| b <= 0x20 || b == 0x7F);
        let parsed = reqwest::Url::parse(url);
        let ok = match parsed {
            Ok(u) if !bad_chars => {
                u.scheme() == "https" && u.host_str().is_some_and(|h| !h.is_empty()) && u.username().is_empty() && u.password().is_none()
            }
            _ => false,
        };
        if !ok {
            return json_err(StatusCode::BAD_REQUEST, "HTTPS 다운로드 주소를 입력해 주세요.");
        }
    }
    if state.db.set_buddy_download_url(url).await.is_err() {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }
    let _ = state
        .db
        .insert_audit_log(
            &AuditInput {
                request_id: ctx.request_id,
                actor_id: Some(sess.user.id),
                actor_name: Some(&sess.user.username),
                actor_role: Some(&sess.user.role),
                action: "member.installer.update",
                target_type: Some("system"),
                target_id: None,
                target_name: Some("tbox-buddy"),
                access_level: None,
                result: "allow",
                reason: None,
                ip: ctx.client_ip.as_deref(),
                user_agent: ctx.user_agent.as_deref(),
                detail: None,
                summary: "PC 비서 다운로드 주소 설정",
            },
            &state.config.audit_log_file,
        )
        .await;
    (StatusCode::OK, Json(json!({ "ok": true }))).into_response()
}

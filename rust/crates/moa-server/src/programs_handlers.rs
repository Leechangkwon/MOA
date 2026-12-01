use std::fmt::Write as _;
use std::fs;

use axum::body::Bytes;
use axum::extract::{Extension, Path as AxumPath, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use chrono::{DateTime, FixedOffset, Utc};
use moa_core::authz::{
    can_read_item, can_upload_at_all, can_upload_level, can_view_audit, PermissionSpec,
    LEVEL_PRIVATE, ROLE_ADMIN,
};
use moa_core::security::{constant_time_eq, verify_argon2id_password, MAX_PASSWORD_BYTES};
use moa_core::storage::storage_path_for;
use moa_core::totp;
use moa_db::audit::AuditInput;
use moa_db::auth::SessionUser;
use moa_db::models::UserRow;
use serde::Serialize;
use serde_json::{json, Value};
use sqlx::FromRow;
use uuid::Uuid;

use crate::files_handlers::{
    build_content_disposition_attachment, load_user_perms, stream_stored_file_response,
    verify_file_sha256,
};
use crate::middleware::{
    check_consent_gate, check_forced_gate, parse_design_prefs, redirect_found, require_admin_sudo,
    require_gated_api_session, resolve_session_with_ip, sidebar_collapsed_from_headers,
    RequestContext,
};
use crate::router::{no_store_html, to_page_user, AppState};
use moa_web::assets::asset_url;
use moa_web::html::escape_html;
use moa_web::shell::{render_canonical_shell, ShellOptions};

fn json_err(status: StatusCode, msg: &'static str) -> Response {
    (status, Json(json!({ "error": msg }))).into_response()
}

fn read_env_flag(key: &str) -> Option<String> {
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

fn may_publish(sess: &SessionUser) -> bool {
    sess.real_role == ROLE_ADMIN && !sess.acting && sess.origin != "api_token"
}

fn valid_program_version(s: &str) -> bool {
    let bytes = s.as_bytes();
    if bytes.is_empty() || bytes.len() > 64 {
        return false;
    }
    if !bytes[0].is_ascii_alphanumeric() {
        return false;
    }
    bytes
        .iter()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'+' | b'-'))
}

fn valid_sha256_lower(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

#[derive(Debug, Clone, Serialize, FromRow)]
struct ProgramListingRow {
    id: Uuid,
    name: String,
    version: String,
    sha256: String,
    size_bytes: i64,
    description: String,
    access_level: String,
    #[serde(skip_serializing)]
    team_id: Option<i64>,
    #[serde(skip_serializing)]
    uploader_id: i64,
    published_at: DateTime<Utc>,
    uploaded_by: String,
}

#[derive(Debug, Clone, FromRow)]
struct ProgramCandidateRow {
    id: Uuid,
    name: String,
}

#[derive(Debug, Clone, FromRow)]
struct ProgramHistoryRow {
    id: Uuid,
    version: String,
    sha256: String,
}

#[derive(Debug, Clone, FromRow)]
struct ProgramFileRow {
    id: i64,
    original_name: String,
    stored_name: String,
    mime: String,
    size_bytes: i64,
    sha256: String,
    access_level: String,
    team_id: Option<i64>,
    uploaded_by: i64,
    scan_status: String,
    program_current: bool,
    program_version: Option<String>,
}

async fn load_visible_programs(
    state: &AppState,
    user: &UserRow,
    perms: &[PermissionSpec],
) -> Result<Vec<ProgramListingRow>, Response> {
    let rows: Vec<ProgramListingRow> = sqlx::query_as(
        "SELECT f.public_id AS id, f.original_name AS name, \
                COALESCE(f.program_version, '') AS version, \
                f.sha256, f.size_bytes, f.description, f.access_level, \
                f.team_id, f.uploaded_by AS uploader_id, \
                COALESCE(f.program_published_at, f.created_at) AS published_at, \
                u.username AS uploaded_by \
           FROM files f \
           JOIN users u ON u.id = f.uploaded_by \
          WHERE f.program AND f.program_current AND f.scan_status = 'clean' \
            AND f.deleted_at IS NULL",
    )
    .fetch_all(state.db.pool())
    .await
    .map_err(|_| json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"))?;

    let visible: Vec<ProgramListingRow> = rows
        .into_iter()
        .filter(|r| {
            r.access_level != LEVEL_PRIVATE
                && can_read_item(
                    &user.role,
                    user.id,
                    user.team_id,
                    perms,
                    &r.access_level,
                    r.team_id,
                    r.uploader_id,
                )
        })
        .take(1)
        .collect();
    Ok(visible)
}

async fn audit_program_deny(
    state: &AppState,
    ctx: &RequestContext,
    user: &UserRow,
    action: &str,
    reason: &str,
) {
    let _ = state
        .db
        .insert_audit_log(
            &AuditInput {
                request_id: ctx.request_id,
                actor_id: Some(user.id),
                actor_name: Some(&user.username),
                actor_role: Some(&user.role),
                action,
                target_type: Some("system"),
                target_id: None,
                target_name: None,
                access_level: None,
                result: "deny",
                reason: Some(reason),
                ip: ctx.client_ip.as_deref(),
                user_agent: ctx.user_agent.as_deref(),
                detail: None,
                summary: "PC 비서 배포 작업 거부",
            },
            &state.config.audit_log_file,
        )
        .await;
}

async fn verify_password_and_otp(
    state: &AppState,
    ctx: &RequestContext,
    user: &UserRow,
    audit_action: &str,
    password: &str,
    otp: &str,
) -> Result<(), Response> {
    if password.is_empty()
        || password.len() > MAX_PASSWORD_BYTES
        || !verify_argon2id_password(password, &user.password_hash)
    {
        audit_program_deny(state, ctx, user, audit_action, "bad_credentials").await;
        let _ = state.db.record_failed_login(user.id).await;
        return Err(json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다"));
    }

    if !user.mfa_enabled {
        audit_program_deny(state, ctx, user, audit_action, "mfa_not_enabled").await;
        return Err(json_err(StatusCode::FORBIDDEN, "요청 값이 올바르지 않습니다"));
    }
    let Some(secret) = user.mfa_secret.as_deref() else {
        audit_program_deny(state, ctx, user, audit_action, "mfa_not_enabled").await;
        return Err(json_err(StatusCode::FORBIDDEN, "요청 값이 올바르지 않습니다"));
    };

    let otp_trimmed = otp.trim();
    if otp_trimmed.len() != 6 || !otp_trimmed.bytes().all(|b| b.is_ascii_digit()) {
        audit_program_deny(state, ctx, user, audit_action, "bad_code").await;
        let _ = state.db.record_failed_login(user.id).await;
        return Err(json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다"));
    }

    let now = Utc::now().timestamp();
    let Some(step) = totp::verify_step(secret, otp_trimmed, 0, now) else {
        audit_program_deny(state, ctx, user, audit_action, "bad_code").await;
        let _ = state.db.record_failed_login(user.id).await;
        return Err(json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다"));
    };

    match state.db.try_advance_mfa_step(user.id, step).await {
        Ok(true) => Ok(()),
        Ok(false) => {
            audit_program_deny(state, ctx, user, audit_action, "otp_reused").await;
            let _ = state.db.record_failed_login(user.id).await;
            Err(json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다"))
        }
        Err(_) => Err(json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류")),
    }
}

// ─── GET /programs & GET /tbox/programs ──────────────────────────────────────

pub async fn programs_page(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let Some(sess) = resolve_session_with_ip(&state, &headers, ctx.client_ip.as_deref()).await
    else {
        return redirect_found("/tbox/login?to=%2Ftbox%2Fprograms");
    };
    if let Some(blocked) =
        check_forced_gate(&state, &ctx, &sess, "GET /programs", true, false).await
    {
        return blocked;
    }
    if let Some(blocked) = check_consent_gate(
        &state,
        &ctx,
        &sess,
        "GET /programs",
        true,
        Some("/tbox/programs"),
    )
    .await
    {
        return blocked;
    }

    let Ok(perms) = load_user_perms(&state, &sess.user.role).await else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    };
    let programs = match load_visible_programs(&state, &sess.user, &perms).await {
        Ok(p) => p,
        Err(res) => return res,
    };

    let publisher = may_publish(&sess);
    let candidates: Vec<ProgramCandidateRow> = if publisher {
        sqlx::query_as(
            "SELECT public_id AS id, original_name AS name \
               FROM files \
              WHERE uploaded_by = $1 AND deleted_at IS NULL AND NOT program \
                AND exec_content AND ext = 'zip' AND access_level = 'admin-only' \
                AND folder_id IS NULL AND scan_status = 'clean' \
                AND cardinality(sensitive_flags) = 0 \
              ORDER BY id DESC LIMIT 50",
        )
        .bind(sess.user.id)
        .fetch_all(state.db.pool())
        .await
        .unwrap_or_default()
    } else {
        Vec::new()
    };

    let history: Vec<ProgramHistoryRow> = if publisher {
        sqlx::query_as(
            "SELECT public_id AS id, COALESCE(program_version, '') AS version, sha256 \
               FROM files \
              WHERE program AND NOT program_current AND deleted_at IS NULL \
                AND scan_status = 'clean' \
              ORDER BY program_published_at DESC LIMIT 10",
        )
        .fetch_all(state.db.pool())
        .await
        .unwrap_or_default()
    } else {
        Vec::new()
    };

    let teams = if publisher {
        state.db.list_active_teams().await.unwrap_or_default()
    } else {
        Vec::new()
    };

    let csrf = moa_core::security::csrf_token(&sess.session_id, &state.config.app_secret);
    let mut body = String::new();
    body.push_str(
        r##"<header class="page-head"><div class="page-head__text"><h1 class="page-head__title">PC 비서 배포함</h1>
<p class="page-head__sub">사용하던 PC 비서의 업데이트를 내려받습니다. 기존 바로가기·파일 팔레트·하나의 트레이를 유지합니다.</p></div></header>
<p><a class="btn btn--quiet" href="/tbox/welcome?section=pc-assistant">받은 다음 어떻게 하나요? 설치·연결 안내</a></p>"##,
    );
    if can_view_audit(&sess.user.role) {
        body.push_str(
            r##"<p><a class="btn btn--quiet" href="/tbox/admin/client-diagnostics">PC 비서 요약 진단·개선 검토</a></p>"##,
        );
    }
    let _ = write!(
        body,
        r##"<div id="programs-root" data-base="/tbox" data-csrf="{csrf}">
<p id="programs-status" class="help" role="status" aria-live="polite"></p>"##,
        csrf = escape_html(&csrf),
    );

    if programs.is_empty() {
        body.push_str(
            r##"<section class="card card--pad"><h2>현재 내려받을 수 있는 배포본이 없습니다</h2><p>새 배포본을 준비하거나 점검하고 있습니다. 관리자는 검증한 이전 배포본을 다시 선택할 수 있습니다. AI는 기존 파일 팔레트(Ctrl+Shift+Space)에서 AI 단추 또는 Ctrl+J로 엽니다.</p><p class="help">기존 바로가기·파일 팔레트·단일 트레이를 유지합니다. 현재 검증 PC의 Ctrl+Alt+Space 등록 충돌과 실제 Gemini 응답 확인은 남아 있습니다.</p></section>"##,
        );
    }

    let kst = FixedOffset::east_opt(9 * 3600).unwrap_or(FixedOffset::east_opt(0).expect("utc"));
    for p in &programs {
        let mb = p.size_bytes as f64 / 1_048_576.0;
        let pub_kst = p.published_at.with_timezone(&kst).format("%Y-%m-%d %H:%M");
        let _ = write!(
            body,
            r##"<section class="card card--pad">
<h2>기존 PC 비서 업데이트 · {ver}</h2>
<p>{desc}</p>
<p>{name} · {mb:.1} MB</p>
<p class="help">올린 사람 {uploader} · 게시 {pub_kst}</p>
<details><summary>파일 확인용 SHA256</summary><textarea readonly rows="2" aria-label="SHA256">{sha}</textarea></details>
<form data-program-download data-id="{id}" data-name="{name}">
<p><label><input type="checkbox" name="ack" required> PC에서 실행하는 프로그램입니다. 게시자와 버전을 확인하고 내려받습니다.</label></p>
<button class="btn btn--primary" type="submit">기존 비서 업데이트 ZIP 받기</button>
</form>
<p>기존 비서 폴더와 설정을 백업하고 트레이에서 종료한 뒤, ZIP을 모두 풀어 주세요. 기존 비서는 update.cmd로 원래 설치 폴더를 선택하고, 처음 설치하면 현재 통합 배포본의 SETUP.cmd → START.cmd 순서로 실행합니다. 자세한 버튼 위치는 위 설치·연결 안내를 따라 주세요.</p>
</section>"##,
            ver = escape_html(&p.version),
            desc = escape_html(&p.description),
            name = escape_html(&p.name),
            uploader = escape_html(&p.uploaded_by),
            sha = escape_html(&p.sha256),
            id = escape_html(&p.id.to_string()),
        );
    }

    if publisher {
        body.push_str(
            r##"<section class="card card--pad"><h2>검증한 기존 비서 업데이트 게시하기</h2>
<p>먼저 <a href="/tbox/">파일 화면</a>에서 ZIP을 최상위 폴더의 ‘관리자 전용’ 등급으로 올리세요. 실행 파일 확인·비밀번호·OTP와 악성코드 검사를 통과한 내 파일만 선택할 수 있습니다.</p>
<p>원본 소스 작업 폴더·설정·키를 올리지 말고, 기존 비서에 적용하는 검증 완료 업데이트 ZIP과 전달받은 SHA256을 확인하세요.</p>"##,
        );
        if candidates.is_empty() {
            body.push_str(
                r##"<p class="help">게시 가능한 검사 완료 ZIP이 없습니다. 검사가 끝난 뒤 새로고침하세요.</p>"##,
            );
        } else {
            body.push_str(
                r##"<form id="program-publish">
<p><label>업데이트 ZIP <select name="file_id" required><option value="">선택하세요</option>"##,
            );
            for c in &candidates {
                let _ = write!(
                    body,
                    "<option value=\"{}\">{}</option>",
                    escape_html(&c.id.to_string()),
                    escape_html(&c.name)
                );
            }
            body.push_str(
                r##"</select></label></p>
<p><label>버전 <input name="version" maxlength="64" pattern="[A-Za-z0-9][A-Za-z0-9._+\-]{0,63}" required placeholder="예: 1.0.0"></label></p>
<p><label>검증 결과의 SHA256 <input name="sha256" maxlength="64" minlength="64" pattern="[a-f0-9]{64}" required autocomplete="off"></label></p>
<p><label>받을 수 있는 범위 <select name="level"><option value="internal">사내</option><option value="public">모든 로그인 회원</option><option value="team">선택한 팀</option><option value="admin-only">관리자 전용</option></select></label></p>
<p><label>팀(팀 등급만) <select name="team_id"><option value="">선택하세요</option>"##,
            );
            for t in &teams {
                let _ = write!(
                    body,
                    "<option value=\"{}\">{}</option>",
                    t.id,
                    escape_html(&t.name)
                );
            }
            body.push_str(
                r##"</select></label></p>
<p><label>내 비밀번호 <input type="password" name="password" autocomplete="current-password" required></label></p>
<p><label>새 OTP 코드 <input name="otp" inputmode="numeric" pattern="[0-9]{6}" autocomplete="one-time-code" required></label></p>
<p><label><input type="checkbox" name="ack" required> 기존 앱 업데이트와 검증 결과를 확인했습니다. 이 버전을 게시하면 이전 버전은 배포 목록에서 내려갑니다.</label></p>
<button class="btn btn--primary" type="submit">업데이트 게시</button>
</form>"##,
            );
        }
        body.push_str("</section>");

        let current_id = programs
            .first()
            .map(|p| p.id.to_string())
            .unwrap_or_default();
        let _ = write!(
            body,
            r##"<section class="card card--pad"><h2>배포 중지·검증본 복원</h2><p>장애가 늘면 새 다운로드를 중단하거나 이미 검사한 이전 ZIP을 다시 선택합니다. 설치된 PC의 코드나 업무 자료를 자동으로 바꾸지 않습니다.</p>
<form id="program-control" data-current="{cur}">
<p><label>대상 <select name="target" required>"##,
            cur = escape_html(&current_id),
        );
        if let Some(cur) = programs.first() {
            let _ = write!(
                body,
                "<option value=\"{}\" data-action=\"withdraw\" data-sha=\"{}\">현재 {} 다운로드 중단</option>",
                escape_html(&cur.id.to_string()),
                escape_html(&cur.sha256),
                escape_html(&cur.version),
            );
        }
        for item in &history {
            let _ = write!(
                body,
                "<option value=\"{}\" data-action=\"restore\" data-sha=\"{}\">{} 검증본 다시 배포</option>",
                escape_html(&item.id.to_string()),
                escape_html(&item.sha256),
                escape_html(&item.version),
            );
        }
        body.push_str(
            r##"</select></label></p>
<p><label>내 비밀번호 <input name="password" type="password" autocomplete="current-password" required></label></p>
<p><label>새 OTP 코드 <input name="otp" inputmode="numeric" pattern="[0-9]{6}" autocomplete="one-time-code" required></label></p>
<p><label><input type="checkbox" name="ack" required> 선택한 배포 변경과 현재 버전을 확인했습니다. 사용자 자료는 복구하거나 삭제하지 않습니다.</label></p>
<button class="btn" type="submit">선택한 배포 변경 적용</button>
</form></section>"##,
        );
    }

    let programs_js = asset_url(&state.config.public_assets_dir, "programs.js");
    let _ = write!(
        body,
        r##"</div>
<script src="{}" defer></script>"##,
        escape_html(&programs_js),
    );

    let prefs = parse_design_prefs(&headers, sess.user.high_contrast);
    let team_name = match sess.user.team_id {
        Some(tid) if sess.acting => state.db.get_team_name(tid).await.ok().flatten(),
        _ => None,
    };
    let opts = ShellOptions {
        title: "PC 비서 배포함",
        active_nav: "programs",
        page_key: "programs",
        msg_top: false,
        help_key: None,
        alerts_pwa: false,
        acting: sess.acting,
        real_role: &sess.real_role,
        acting_team_name: team_name.as_deref(),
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

// ─── GET/POST /api/programs ──────────────────────────────────────────────────

pub async fn get_programs(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let sess = match require_gated_api_session(&state, &ctx, &headers, "GET /api/programs", false)
        .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    let Ok(perms) = load_user_perms(&state, &sess.user.role).await else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    };
    let programs = match load_visible_programs(&state, &sess.user, &perms).await {
        Ok(p) => p,
        Err(res) => return res,
    };
    (StatusCode::OK, Json(json!({ "programs": programs }))).into_response()
}

pub async fn post_programs(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let sess = match require_gated_api_session(&state, &ctx, &headers, "POST /api/programs", true)
        .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };

    let Ok(perms) = load_user_perms(&state, &sess.user.role).await else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    };
    if !can_upload_at_all(&sess.user.role, &perms) || !may_publish(&sess) {
        return json_err(StatusCode::FORBIDDEN, "권한이 없습니다");
    }

    if body.len() > 4096 {
        return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다");
    }
    let Ok(Value::Object(obj)) = serde_json::from_slice::<Value>(&body) else {
        return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다");
    };
    const KEYS: [&str; 8] = [
        "ack", "file_id", "level", "otp", "password", "sha256", "team_id", "version",
    ];
    if obj.len() != KEYS.len() || !KEYS.iter().all(|k| obj.contains_key(*k)) {
        return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다");
    }

    if obj.get("ack").and_then(Value::as_bool) != Some(true) {
        return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다");
    }
    let Some(file_id) = obj
        .get("file_id")
        .and_then(Value::as_str)
        .filter(|s| s.len() == 36)
        .and_then(|s| Uuid::parse_str(s).ok())
    else {
        return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다");
    };
    let Some(version) = obj.get("version").and_then(Value::as_str) else {
        return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다");
    };
    if !valid_program_version(version) {
        return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다");
    }
    let Some(sha256) = obj.get("sha256").and_then(Value::as_str) else {
        return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다");
    };
    if !valid_sha256_lower(sha256) {
        return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다");
    }
    let Some(level) = obj.get("level").and_then(Value::as_str) else {
        return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다");
    };
    if !matches!(level, "public" | "internal" | "team" | "admin-only") {
        return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다");
    }
    let Some(password) = obj.get("password").and_then(Value::as_str) else {
        return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다");
    };
    let Some(otp) = obj.get("otp").and_then(Value::as_str) else {
        return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다");
    };

    let team_id = match obj.get("team_id") {
        Some(Value::Null) => None,
        Some(v) => {
            if v.is_f64() && v.as_i64().is_none() {
                return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다");
            }
            match v.as_i64() {
                Some(id) if id >= 1 => Some(id),
                _ => return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다"),
            }
        }
        None => return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다"),
    };
    if (level == "team") != team_id.is_some() {
        return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다");
    }
    if !can_upload_level(&sess.user.role, sess.user.team_id, &perms, level, team_id) {
        return json_err(StatusCode::FORBIDDEN, "권한이 없습니다");
    }
    if let Some(tid) = team_id {
        match state.db.team_exists_active(tid).await {
            Ok(true) => {}
            Ok(false) => return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다"),
            Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
        }
    }

    if read_env_flag("SCAN_ENABLED").as_deref() != Some("1") {
        return json_err(
            StatusCode::SERVICE_UNAVAILABLE,
            "파일 검사가 켜져 있어야 게시할 수 있습니다.",
        );
    }

    if let Err(res) = verify_password_and_otp(
        &state,
        &ctx,
        &sess.user,
        "program.publish",
        password,
        otp,
    )
    .await
    {
        return res;
    }

    let mut tx = match state.db.pool().begin().await {
        Ok(t) => t,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    if sqlx::query("SELECT pg_advisory_xact_lock(74626701)")
        .execute(&mut *tx)
        .await
        .is_err()
    {
        let _ = tx.rollback().await;
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    let conflict: Option<i32> = sqlx::query_scalar(
        "SELECT 1 FROM files WHERE program AND program_version = $1 AND sha256 <> $2 LIMIT 1",
    )
    .bind(version)
    .bind(sha256)
    .fetch_optional(&mut *tx)
    .await
    .unwrap_or(None);
    if conflict.is_some() {
        let _ = tx.rollback().await;
        return json_err(
            StatusCode::CONFLICT,
            "같은 버전에 다른 코드가 이미 있습니다. 새 버전으로 게시하세요.",
        );
    }

    let file: Option<ProgramFileRow> = match sqlx::query_as(
        "SELECT id, original_name, stored_name, mime, size_bytes, sha256, \
                access_level, team_id, uploaded_by, scan_status, program_current, program_version \
           FROM files \
          WHERE public_id = $1 AND uploaded_by = $2 AND deleted_at IS NULL \
            AND NOT program AND exec_content AND ext = 'zip' \
            AND access_level = 'admin-only' AND folder_id IS NULL \
            AND scan_status = 'clean' AND cardinality(sensitive_flags) = 0 \
          FOR UPDATE",
    )
    .bind(file_id)
    .bind(sess.user.id)
    .fetch_optional(&mut *tx)
    .await
    {
        Ok(r) => r,
        Err(_) => {
            let _ = tx.rollback().await;
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
        }
    };

    let Some(file) = file else {
        let _ = tx.rollback().await;
        return json_err(
            StatusCode::CONFLICT,
            "선택한 파일의 상태가 바뀌었습니다. 다시 확인해 주세요.",
        );
    };
    if !constant_time_eq(&file.sha256, sha256) {
        let _ = tx.rollback().await;
        return json_err(
            StatusCode::CONFLICT,
            "선택한 파일의 상태가 바뀌었습니다. 다시 확인해 주세요.",
        );
    }

    let scanned: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM audit_logs \
          WHERE action = 'file.scan' AND result = 'allow' \
            AND target_type = 'file' AND target_id = $1 AND detail->>'sha256' = $2 \
          LIMIT 1",
    )
    .bind(file.id)
    .bind(&file.sha256)
    .fetch_optional(&mut *tx)
    .await
    .unwrap_or(None);
    if scanned.is_none() {
        let _ = tx.rollback().await;
        return json_err(
            StatusCode::CONFLICT,
            "이 파일의 악성코드 검사 완료 기록이 없습니다. 다시 검사해 주세요.",
        );
    }

    let Ok(disk_path) = storage_path_for(&state.config.storage_dir, &file.stored_name) else {
        let _ = tx.rollback().await;
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    };
    if !matches!(verify_file_sha256(&disk_path, &file.sha256).await, Ok(true)) {
        let _ = tx.rollback().await;
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    if sqlx::query("UPDATE files SET program_current = false WHERE program AND program_current")
        .execute(&mut *tx)
        .await
        .is_err()
        || sqlx::query(
            "UPDATE files \
                SET program = true, program_current = true, program_version = $2, \
                    program_published_at = clock_timestamp(), access_level = $3, team_id = $4 \
              WHERE id = $1",
        )
        .bind(file.id)
        .bind(version)
        .bind(level)
        .bind(team_id)
        .execute(&mut *tx)
        .await
        .is_err()
    {
        let _ = tx.rollback().await;
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    if tx.commit().await.is_err() {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    let detail = json!({
        "sha256": file.sha256,
        "version": version,
        "otp_verified": true,
    });
    let _ = state
        .db
        .insert_audit_log(
            &AuditInput {
                request_id: ctx.request_id,
                actor_id: Some(sess.user.id),
                actor_name: Some(&sess.user.username),
                actor_role: Some(&sess.user.role),
                action: "program.publish",
                target_type: Some("file"),
                target_id: Some(file.id),
                target_name: Some(&file.original_name),
                access_level: Some(level),
                result: "allow",
                reason: None,
                ip: ctx.client_ip.as_deref(),
                user_agent: ctx.user_agent.as_deref(),
                detail: Some(&detail),
                summary: "PC 비서 배포본 게시",
            },
            &state.config.audit_log_file,
        )
        .await;

    (StatusCode::CREATED, Json(json!({ "ok": true }))).into_response()
}

// ─── POST /api/programs/{id}/download ────────────────────────────────────────

pub async fn post_program_download(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(id_str): AxumPath<String>,
    body: Bytes,
) -> Response {
    let sess = match require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "POST /api/programs/{id}/download",
        true,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };

    if body.len() > 256 {
        return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다");
    }
    let Ok(Value::Object(obj)) = serde_json::from_slice::<Value>(&body) else {
        return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다");
    };
    if obj.len() != 1 || obj.get("ack").and_then(Value::as_bool) != Some(true) {
        return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다");
    }

    let Ok(pid) = Uuid::parse_str(&id_str) else {
        return json_err(StatusCode::NOT_FOUND, "찾을 수 없습니다");
    };

    let file: Option<ProgramFileRow> = match sqlx::query_as(
        "SELECT id, original_name, stored_name, mime, size_bytes, sha256, \
                access_level, team_id, uploaded_by, scan_status, program_current, program_version \
           FROM files \
          WHERE public_id = $1 AND program AND program_current AND deleted_at IS NULL",
    )
    .bind(pid)
    .fetch_optional(state.db.pool())
    .await
    {
        Ok(r) => r,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let Some(file) = file else {
        return json_err(StatusCode::NOT_FOUND, "찾을 수 없습니다");
    };

    let Ok(perms) = load_user_perms(&state, &sess.user.role).await else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    };

    let (allowed, granted_by) = if file.access_level == LEVEL_PRIVATE {
        match state
            .db
            .private_reach(sess.user.id, "file", file.id)
            .await
            .ok()
            .flatten()
            .as_deref()
        {
            Some("owner") => (true, "owner"),
            Some("write" | "view") => (true, "grant"),
            _ => (false, "role_not_permitted"),
        }
    } else if can_read_item(
        &sess.user.role,
        sess.user.id,
        sess.user.team_id,
        &perms,
        &file.access_level,
        file.team_id,
        file.uploaded_by,
    ) {
        (true, "role")
    } else {
        (false, "role_not_permitted")
    };

    if !allowed {
        let _ = state
            .db
            .insert_audit_log(
                &AuditInput {
                    request_id: ctx.request_id,
                    actor_id: Some(sess.user.id),
                    actor_name: Some(&sess.user.username),
                    actor_role: Some(&sess.user.role),
                    action: "program.download",
                    target_type: Some("file"),
                    target_id: Some(file.id),
                    target_name: None,
                    access_level: None,
                    result: "deny",
                    reason: Some(granted_by),
                    ip: ctx.client_ip.as_deref(),
                    user_agent: ctx.user_agent.as_deref(),
                    detail: None,
                    summary: "PC 비서 다운로드 거부",
                },
                &state.config.audit_log_file,
            )
            .await;
        return json_err(StatusCode::FORBIDDEN, "권한이 없습니다");
    }

    if file.scan_status != "clean" {
        return json_err(StatusCode::LOCKED, "파일 검사가 끝나지 않아 받을 수 없습니다.");
    }

    let Ok(disk_path) = storage_path_for(&state.config.storage_dir, &file.stored_name) else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    };
    if !matches!(verify_file_sha256(&disk_path, &file.sha256).await, Ok(true)) {
        let _ = state
            .db
            .insert_audit_log(
                &AuditInput {
                    request_id: ctx.request_id,
                    actor_id: Some(sess.user.id),
                    actor_name: Some(&sess.user.username),
                    actor_role: Some(&sess.user.role),
                    action: "program.download",
                    target_type: Some("file"),
                    target_id: Some(file.id),
                    target_name: None,
                    access_level: None,
                    result: "error",
                    reason: Some("hash_mismatch"),
                    ip: ctx.client_ip.as_deref(),
                    user_agent: ctx.user_agent.as_deref(),
                    detail: None,
                    summary: "PC 비서 파일 무결성 검증 실패",
                },
                &state.config.audit_log_file,
            )
            .await;
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "파일을 확인할 수 없습니다.");
    }

    let disp = build_content_disposition_attachment(&file.original_name);
    let Ok(res) =
        stream_stored_file_response(&disk_path, &file.mime, file.size_bytes, disp, false).await
    else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    };

    let detail = json!({
        "sha256": file.sha256,
        "version": file.program_version,
        "granted_by": granted_by,
    });
    let _ = state
        .db
        .insert_audit_log(
            &AuditInput {
                request_id: ctx.request_id,
                actor_id: Some(sess.user.id),
                actor_name: Some(&sess.user.username),
                actor_role: Some(&sess.user.role),
                action: "program.download",
                target_type: Some("file"),
                target_id: Some(file.id),
                target_name: Some(&file.original_name),
                access_level: Some(&file.access_level),
                result: "allow",
                reason: None,
                ip: ctx.client_ip.as_deref(),
                user_agent: ctx.user_agent.as_deref(),
                detail: Some(&detail),
                summary: "PC 비서 다운로드",
            },
            &state.config.audit_log_file,
        )
        .await;

    res
}

// ─── POST /api/programs/{id}/restore & /withdraw ─────────────────────────────

pub async fn post_program_restore(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(id_str): AxumPath<String>,
    body: Bytes,
) -> Response {
    handle_program_control(
        state,
        ctx,
        headers,
        id_str,
        body,
        "restore",
        "POST /api/programs/{id}/restore",
    )
    .await
}

pub async fn post_program_withdraw(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(id_str): AxumPath<String>,
    body: Bytes,
) -> Response {
    handle_program_control(
        state,
        ctx,
        headers,
        id_str,
        body,
        "withdraw",
        "POST /api/programs/{id}/withdraw",
    )
    .await
}

async fn handle_program_control(
    state: AppState,
    ctx: RequestContext,
    headers: HeaderMap,
    id_str: String,
    body: Bytes,
    action: &'static str,
    route_pattern: &'static str,
) -> Response {
    let sess = match require_gated_api_session(&state, &ctx, &headers, route_pattern, true).await {
        Ok(s) => s,
        Err(res) => return res,
    };

    let Ok(perms) = load_user_perms(&state, &sess.user.role).await else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    };
    if !can_upload_at_all(&sess.user.role, &perms) || !may_publish(&sess) {
        return json_err(StatusCode::FORBIDDEN, "권한이 없습니다");
    }

    if id_str.len() != 36 {
        return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다");
    }
    let Ok(target_uuid) = Uuid::parse_str(&id_str) else {
        return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다");
    };
    if body.len() > 2048 {
        return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다");
    }
    let Ok(Value::Object(obj)) = serde_json::from_slice::<Value>(&body) else {
        return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다");
    };
    const KEYS: [&str; 5] = ["ack", "expected_current_id", "otp", "password", "sha256"];
    if obj.len() != KEYS.len() || !KEYS.iter().all(|k| obj.contains_key(*k)) {
        return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다");
    }
    if obj.get("ack").and_then(Value::as_bool) != Some(true) {
        return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다");
    }
    let Some(password) = obj.get("password").and_then(Value::as_str) else {
        return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다");
    };
    let Some(otp) = obj.get("otp").and_then(Value::as_str) else {
        return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다");
    };
    let Some(sha256) = obj.get("sha256").and_then(Value::as_str) else {
        return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다");
    };
    if !valid_sha256_lower(sha256) {
        return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다");
    }
    let expected_current_id = match obj.get("expected_current_id") {
        Some(Value::Null) => None,
        Some(Value::String(s)) if s.len() == 36 => match Uuid::parse_str(s) {
            Ok(u) => Some(u),
            Err(_) => return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다"),
        },
        _ => return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다"),
    };

    if let Err(res) = verify_password_and_otp(
        &state,
        &ctx,
        &sess.user,
        "program.control",
        password,
        otp,
    )
    .await
    {
        return res;
    }

    let mut tx = match state.db.pool().begin().await {
        Ok(t) => t,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    if sqlx::query("SELECT pg_advisory_xact_lock(74626701)")
        .execute(&mut *tx)
        .await
        .is_err()
    {
        let _ = tx.rollback().await;
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    let current: Option<Uuid> = match sqlx::query_scalar(
        "SELECT public_id FROM files WHERE program AND program_current FOR UPDATE",
    )
    .fetch_optional(&mut *tx)
    .await
    {
        Ok(c) => c,
        Err(_) => {
            let _ = tx.rollback().await;
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
        }
    };
    if current != expected_current_id {
        let _ = tx.rollback().await;
        return json_err(
            StatusCode::CONFLICT,
            "현재 배포본이 바뀌었습니다. 새로 확인한 뒤 선택하세요.",
        );
    }

    let file: Option<ProgramFileRow> = match sqlx::query_as(
        "SELECT id, original_name, stored_name, mime, size_bytes, sha256, \
                access_level, team_id, uploaded_by, scan_status, program_current, program_version \
           FROM files \
          WHERE public_id = $1 AND program AND deleted_at IS NULL AND scan_status = 'clean' \
          FOR UPDATE",
    )
    .bind(target_uuid)
    .fetch_optional(&mut *tx)
    .await
    {
        Ok(r) => r,
        Err(_) => {
            let _ = tx.rollback().await;
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
        }
    };

    let Some(file) = file else {
        let _ = tx.rollback().await;
        return json_err(StatusCode::CONFLICT, "선택한 배포본의 상태가 바뀌었습니다.");
    };
    if !constant_time_eq(&file.sha256, sha256)
        || (action == "withdraw" && !file.program_current)
    {
        let _ = tx.rollback().await;
        return json_err(StatusCode::CONFLICT, "선택한 배포본의 상태가 바뀌었습니다.");
    }

    if action == "restore" {
        let scanned: Option<i32> = sqlx::query_scalar(
            "SELECT 1 FROM audit_logs \
              WHERE action = 'file.scan' AND result = 'allow' \
                AND target_type = 'file' AND target_id = $1 AND detail->>'sha256' = $2 \
              LIMIT 1",
        )
        .bind(file.id)
        .bind(&file.sha256)
        .fetch_optional(&mut *tx)
        .await
        .unwrap_or(None);

        let hash_ok = match storage_path_for(&state.config.storage_dir, &file.stored_name) {
            Ok(path) if path.is_file() => {
                matches!(verify_file_sha256(&path, &file.sha256).await, Ok(true))
            }
            _ => false,
        };
        if scanned.is_none() || !hash_ok {
            let _ = tx.rollback().await;
            return json_err(
                StatusCode::CONFLICT,
                "검사 기록과 원본 무결성을 확인하지 못했습니다.",
            );
        }
    }

    if sqlx::query("UPDATE files SET program_current = false WHERE program AND program_current")
        .execute(&mut *tx)
        .await
        .is_err()
    {
        let _ = tx.rollback().await;
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    if action == "restore"
        && sqlx::query("UPDATE files SET program_current = true WHERE id = $1")
            .bind(file.id)
            .execute(&mut *tx)
            .await
            .is_err()
    {
        let _ = tx.rollback().await;
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    if tx.commit().await.is_err() {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    let audit_action = if action == "restore" {
        "program.restore"
    } else {
        "program.withdraw"
    };
    let detail = json!({
        "sha256": file.sha256,
        "version": file.program_version,
        "otp_verified": true,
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
                target_type: Some("file"),
                target_id: Some(file.id),
                target_name: Some(&file.original_name),
                access_level: None,
                result: "allow",
                reason: None,
                ip: ctx.client_ip.as_deref(),
                user_agent: ctx.user_agent.as_deref(),
                detail: Some(&detail),
                summary: if action == "restore" {
                    "PC 비서 검증본 복원"
                } else {
                    "PC 비서 배포 중단"
                },
            },
            &state.config.audit_log_file,
        )
        .await;

    (StatusCode::OK, Json(json!({ "ok": true }))).into_response()
}

// ─── POST /api/member-installer ──────────────────────────────────────────────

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
        let ok = match reqwest::Url::parse(url) {
            Ok(u) if !bad_chars => {
                u.scheme() == "https"
                    && u.host_str().is_some_and(|h| !h.is_empty())
                    && u.username().is_empty()
                    && u.password().is_none()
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

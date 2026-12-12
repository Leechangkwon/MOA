//! 문서 리뷰 · 피드백 (`/review/`) 페이지와 API 핸들러.
//!
//! - `GET  /review/` · `/review/{id}`               문서 목록 및 리뷰 보드 HTML 셸
//! - `GET  /review/api/docs`                        열람 가능한 리뷰 문서 목록 · 팀 목록
//! - `POST /review/api/docs`                        멀티파트 문서 업로드 (v1 생성)
//! - `POST /review/api/docs/import`                 자료실(`tbox`) · 커뮤니티(`community`) 첨부 가져오기
//! - `GET/PATCH/DELETE /review/api/docs/{id}`       문서 상세 조회 · 메타 수정 · 보관
//! - `POST /review/api/docs/{id}/versions`          새 버전(`v+1`) 업로드
//! - `GET  /review/api/docs/{id}/versions/{ver}/raw-html`   샌드박스 iframe용 HTML 원본 서빙
//! - `GET  /review/api/docs/{id}/versions/{ver}/source`     안전한 인라인 PDF/이미지 미리보기
//! - `GET  /review/api/docs/{id}/versions/{ver}/download`   원본/수정 파일 첨부 다운로드
//! - `GET  /review/api/docs/{id}/versions/{ver}/report`     Markdown/HTML 리뷰 리포트 생성
//! - `GET  /review/api/docs/{id}/versions/{ver}/pages/{num}/image`       렌더링된 페이지 PNG/이미지
//! - `GET/PATCH /review/api/docs/{id}/versions/{ver}/pages/{num}/blocks` HTML 문구 블록 조회·직접 수정
//! - `GET/POST  /review/api/docs/{id}/versions/{ver}/pages/{num}/elements` Excalidraw 요소 증분 동기화
//! - `POST /review/api/docs/{id}/versions/{ver}/pages/{num}/relay-ticket` 실시간 공동작업 WS 티켓
//! - `PATCH /review/api/docs/{id}/versions/{ver}/pages/{num}/meta`        페이지 상태·태그 갱신
//! - `GET/POST /review/api/docs/{id}/versions/{ver}/pages/{num}/comments` 페이지 피드백·답글
//! - `PATCH/DELETE /review/api/comments/{cid}`      댓글 본문 수정 · 해결 표시 · 삭제

use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use axum::body::Body;
use axum::extract::{Extension, Multipart, Path, Query, State};
use axum::http::header::{
    CACHE_CONTROL, CONTENT_DISPOSITION, CONTENT_LENGTH, CONTENT_SECURITY_POLICY, CONTENT_TYPE,
    REFERRER_POLICY, RETRY_AFTER, X_CONTENT_TYPE_OPTIONS, X_FRAME_OPTIONS,
};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use hmac::{Hmac, Mac};
use moa_community::attachments::resolve_readable_attachment_for_review;
use moa_community::context::CommunityState;
use moa_core::authz::{can_admin, can_community_write, ROLE_GUEST};
use moa_core::security::csrf_token;
use moa_core::storage::storage_path_for;
use moa_core::RequestContext;
use moa_db::audit::AuditInput;
use moa_db::models::UserRow;
use moa_db::review::{
    NewReviewDocInput, NewReviewPageInput, NewReviewVersionInput, ReviewDocRow,
    UpsertReviewElementInput,
};
use moa_web::html::escape_html;
use moa_web::shell::{render_module_shell, ModuleShellExtra, ShellModule, ShellOptions};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::Sha256;
use uuid::Uuid;

use crate::files_handlers::{can_read_file_effective, load_user_perms};
use crate::middleware::{
    check_consent_gate, check_forced_gate, parse_design_prefs, redirect_found,
    require_gated_api_session, resolve_session_with_ip, sidebar_collapsed_from_headers,
};
use crate::review_engine::{
    apply_html_block_edits, atomic_write_review_file, build_review_report_outputs,
    extract_html_page_blocks, is_valid_review_status, is_valid_visibility,
    prepare_review_version_files, render_single_html_slide, safe_review_resolve,
    sanitize_review_elements_batch, sanitize_uploaded_html, sha256_bytes_hex,
    validate_review_upload, HtmlBlockPatchInput, MAX_REVIEW_UPLOAD_BYTES,
};
use crate::router::{no_store_html, to_page_user, AppState};

type HmacSha256 = Hmac<Sha256>;

fn review_board_csp(app_url: &str) -> String {
    let trimmed = app_url.trim().trim_end_matches('/');
    let ws_origin = if let Some(host) = trimmed.strip_prefix("https://") {
        format!("'self' wss://{host}")
    } else if let Some(host) = trimmed.strip_prefix("http://") {
        format!("'self' ws://{host}")
    } else {
        "'self'".to_string()
    };
    format!(
        "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self' data: blob:; font-src 'self' data:; connect-src {ws_origin}; frame-src 'self'; manifest-src 'self'; object-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'self'"
    )
}

const RAW_HTML_SANDBOX_CSP: &str = "sandbox; default-src 'none'; style-src 'unsafe-inline' data:; img-src data:; font-src data:; script-src 'none'; connect-src 'none'; form-action 'none'; frame-ancestors 'self'";

fn json_err(status: StatusCode, msg: &str) -> Response {
    let mut res = (status, Json(json!({ "error": msg }))).into_response();
    res.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    res
}

fn no_store_json<T: Serialize>(status: StatusCode, body: T) -> Response {
    let mut res = (status, Json(body)).into_response();
    res.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    res
}

fn can_read_doc(user: &UserRow, doc: &ReviewDocRow) -> bool {
    if doc.archived_at.is_some() {
        return false;
    }
    if can_admin(&user.role) || doc.created_by == user.id {
        return true;
    }
    match doc.visibility.as_str() {
        "company" => user.role != ROLE_GUEST,
        "team" => {
            user.role != ROLE_GUEST && user.team_id.is_some() && doc.team_id == user.team_id
        }
        _ => false,
    }
}

fn can_edit_doc(user: &UserRow, doc: &ReviewDocRow) -> bool {
    if user.role == ROLE_GUEST || !can_community_write(&user.role) {
        return false;
    }
    can_read_doc(user, doc)
}

fn can_manage_doc(user: &UserRow, doc: &ReviewDocRow) -> bool {
    if doc.archived_at.is_some() {
        return false;
    }
    doc.created_by == user.id || can_admin(&user.role)
}

fn content_disposition(kind: &str, raw_name: &str) -> String {
    let clean: String = raw_name
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '"' | '\\' | '/' | ';') {
                '_'
            } else {
                c
            }
        })
        .collect();
    let ascii_fallback: String = clean
        .chars()
        .map(|c| if c.is_ascii() && !c.is_control() { c } else { '_' })
        .collect();
    let encoded: String = clean
        .bytes()
        .flat_map(|b| {
            if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
                vec![b as char]
            } else {
                format!("%{b:02X}").chars().collect()
            }
        })
        .collect();
    format!("{kind}; filename=\"{ascii_fallback}\"; filename*=UTF-8''{encoded}")
}

fn mime_for_rel_path(rel: &str) -> &'static str {
    let lower = rel.to_ascii_lowercase();
    if lower.ends_with(".png") {
        "image/png"
    } else if lower.ends_with(".jpg") || lower.ends_with(".jpeg") {
        "image/jpeg"
    } else if lower.ends_with(".gif") {
        "image/gif"
    } else if lower.ends_with(".webp") {
        "image/webp"
    } else if lower.ends_with(".pdf") {
        "application/pdf"
    } else if lower.ends_with(".html") || lower.ends_with(".htm") {
        "text/html; charset=utf-8"
    } else {
        "application/octet-stream"
    }
}

async fn write_review_audit(
    state: &AppState,
    ctx: &RequestContext,
    user: &UserRow,
    action: &str,
    target_type: Option<&str>,
    target_id: Option<i64>,
    target_name: Option<&str>,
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
                actor_id: Some(user.id),
                actor_name: Some(&user.username),
                actor_role: Some(&user.role),
                action,
                target_type,
                target_id,
                target_name,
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

async fn resolve_team_scope(
    state: &AppState,
    user: &UserRow,
    visibility: &str,
    requested_team_id: Option<i64>,
) -> Result<(String, Option<i64>), &'static str> {
    let vis = visibility.trim();
    if !is_valid_visibility(vis) {
        return Err("공개 범위는 private · team · company 중 하나여야 합니다");
    }
    if vis != "team" {
        return Ok((vis.to_string(), None));
    }
    let tid = requested_team_id.or(user.team_id);
    let Some(tid) = tid else {
        return Err("팀 공개 문서를 만들려면 대상 팀을 선택해야 합니다");
    };
    if !can_admin(&user.role) && user.team_id != Some(tid) {
        return Err("본인 소속 팀으로만 팀 문서를 공개할 수 있습니다");
    }
    let ok = state
        .db
        .team_exists_active(tid)
        .await
        .map_err(|_| "서버 오류")?;
    if !ok {
        return Err("유효하지 않은 팀입니다");
    }
    Ok(("team".to_string(), Some(tid)))
}

fn default_title_from_filename(name: &str) -> String {
    let stripped = name
        .rsplit_once('.')
        .map(|(stem, _)| stem)
        .unwrap_or(name)
        .trim();
    if stripped.is_empty() {
        "제목 없는 문서".to_string()
    } else {
        stripped.chars().take(160).collect()
    }
}

fn clean_title(raw: &str, fallback_name: &str) -> String {
    let t = raw.trim();
    if t.is_empty() {
        default_title_from_filename(fallback_name)
    } else {
        t.chars().take(180).collect()
    }
}

fn clean_tags(raw: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for item in raw {
        let s = item.trim();
        if s.is_empty() || s.chars().count() > 32 {
            continue;
        }
        let tag = if s.starts_with('#') {
            s.to_string()
        } else {
            format!("#{s}")
        };
        if !out.contains(&tag) {
            out.push(tag);
        }
        if out.len() >= 12 {
            break;
        }
    }
    out
}

pub async fn review_root_redirect() -> Response {
    redirect_found("/review/")
}

pub async fn review_index_page(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let Some(sess) = resolve_session_with_ip(&state, &headers, ctx.client_ip.as_deref()).await else {
        return redirect_found("/tbox/login?to=/review/");
    };
    if let Some(blocked) =
        check_forced_gate(&state, &ctx, &sess, "GET /review/", true, false).await
    {
        return blocked;
    }
    if let Some(blocked) =
        check_consent_gate(&state, &ctx, &sess, "GET /review/", true, Some("/review/")).await
    {
        return blocked;
    }

    let csrf = csrf_token(&sess.session_id, &state.config.app_secret);
    let prefs = parse_design_prefs(&headers, sess.user.high_contrast);
    let can_write = if sess.user.role != ROLE_GUEST && can_community_write(&sess.user.role) {
        "1"
    } else {
        "0"
    };
    let team_name = match sess.user.team_id {
        Some(tid) if sess.acting => state.db.get_team_name(tid).await.ok().flatten(),
        _ => None,
    };
    let opts = ShellOptions {
        title: "문서 리뷰 · 피드백",
        active_nav: "review-list",
        page_key: "review-index",
        msg_top: false,
        help_key: Some("review"),
        alerts_pwa: false,
        acting: sess.acting,
        real_role: &sess.real_role,
        acting_team_name: team_name.as_deref(),
        sidebar_collapsed: sidebar_collapsed_from_headers(&headers),
    };
    let extra = ModuleShellExtra {
        module: ShellModule::Review,
        cafe_area: false,
        palette_ver: None,
        page_css: &["review.css"],
        extra_defer_scripts: &["review.js"],
        page_kind: None,
        sidebar_projects: &[],
        sidebar_projects_more: false,
    };

    let body = format!(
        r##"<section id="review-index-app" class="review-index" data-csrf="{csrf}" data-user-id="{uid}" data-role="{role}" data-can-write="{can_write}" aria-live="polite">
  <p class="help">문서 리뷰 목록을 불러오는 중입니다…</p>
</section>"##,
        csrf = escape_html(&csrf),
        uid = sess.user.id,
        role = escape_html(&sess.user.role),
        can_write = can_write,
    );

    no_store_html(
        StatusCode::OK,
        render_module_shell(
            &state.config.public_assets_dir,
            &state.config.repo_root,
            &prefs,
            &to_page_user(&sess.user),
            &opts,
            &extra,
            &body,
        ),
    )
}

pub async fn review_board_page(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Path(doc_id_str): Path<String>,
) -> Response {
    let Ok(doc_uuid) = Uuid::parse_str(doc_id_str.trim()) else {
        return no_store_html(
            StatusCode::NOT_FOUND,
            "<!DOCTYPE html><html lang=\"ko\"><body><p>리뷰 문서를 찾을 수 없습니다.</p></body></html>".to_string(),
        );
    };
    let login_to = format!("/tbox/login?to=/review/{doc_uuid}");
    let Some(sess) = resolve_session_with_ip(&state, &headers, ctx.client_ip.as_deref()).await else {
        return redirect_found(&login_to);
    };
    if let Some(blocked) =
        check_forced_gate(&state, &ctx, &sess, "GET /review/{id}", true, false).await
    {
        return blocked;
    }
    let cur_path = format!("/review/{doc_uuid}");
    if let Some(blocked) = check_consent_gate(
        &state,
        &ctx,
        &sess,
        "GET /review/{id}",
        true,
        Some(&cur_path),
    )
    .await
    {
        return blocked;
    }

    let doc = match state.db.find_review_doc_by_public_id(doc_uuid).await {
        Ok(Some(d)) => d,
        Ok(None) => {
            return no_store_html(
                StatusCode::NOT_FOUND,
                "<!DOCTYPE html><html lang=\"ko\"><body><p>리뷰 문서를 찾을 수 없습니다.</p><p><a href=\"/review/\">목록으로 돌아가기</a></p></body></html>".to_string(),
            );
        }
        Err(_) => {
            return no_store_html(
                StatusCode::INTERNAL_SERVER_ERROR,
                "<!DOCTYPE html><html lang=\"ko\"><body><p>서버 오류</p></body></html>".to_string(),
            );
        }
    };
    if !can_read_doc(&sess.user, &doc) {
        return no_store_html(
            StatusCode::FORBIDDEN,
            "<!DOCTYPE html><html lang=\"ko\"><body><p>이 리뷰 문서를 볼 권한이 없습니다.</p><p><a href=\"/review/\">목록으로 돌아가기</a></p></body></html>".to_string(),
        );
    }

    let csrf = csrf_token(&sess.session_id, &state.config.app_secret);
    let prefs = parse_design_prefs(&headers, sess.user.high_contrast);
    let page_title = format!("{} — 문서 리뷰", doc.title);
    let team_name = match sess.user.team_id {
        Some(tid) if sess.acting => state.db.get_team_name(tid).await.ok().flatten(),
        _ => None,
    };
    let opts = ShellOptions {
        title: &page_title,
        active_nav: "review-board",
        page_key: "review-board",
        msg_top: false,
        help_key: Some("review"),
        alerts_pwa: false,
        acting: sess.acting,
        real_role: &sess.real_role,
        acting_team_name: team_name.as_deref(),
        sidebar_collapsed: true,
    };
    let vendor_ver = moa_web::assets::asset_hash_12(
        &state.config.public_assets_dir,
        "community/vendor/excalidraw/editor.js",
    );
    let extra = ModuleShellExtra {
        module: ShellModule::Review,
        cafe_area: false,
        palette_ver: None,
        page_css: &["community/vendor/excalidraw/editor.css", "review.css"],
        extra_defer_scripts: &["review-board.js"],
        page_kind: None,
        sidebar_projects: &[],
        sidebar_projects_more: false,
    };

    let body = format!(
        r##"<section id="review-board-app" class="review-board" data-doc-id="{doc_id}" data-csrf="{csrf}" data-user-id="{uid}" data-user-name="{uname}" data-can-edit="{can_edit}" data-can-manage="{can_manage}" data-vendor-version="{vendor_ver}" aria-live="polite">
  <p class="help">리뷰 보드를 불러오는 중입니다…</p>
</section>"##,
        doc_id = escape_html(&doc.public_id.to_string()),
        csrf = escape_html(&csrf),
        uid = sess.user.id,
        uname = escape_html(
            sess.user
                .display_name
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(&sess.user.username)
        ),
        can_edit = if can_edit_doc(&sess.user, &doc) { "1" } else { "0" },
        can_manage = if can_manage_doc(&sess.user, &doc) { "1" } else { "0" },
        vendor_ver = escape_html(&vendor_ver),
    );

    let html = render_module_shell(
        &state.config.public_assets_dir,
        &state.config.repo_root,
        &prefs,
        &to_page_user(&sess.user),
        &opts,
        &extra,
        &body,
    );
    let mut res = no_store_html(StatusCode::OK, html);
    if let Ok(hv) = HeaderValue::from_str(&review_board_csp(&state.config.app_url)) {
        res.headers_mut().insert(CONTENT_SECURITY_POLICY, hv);
    }
    res
}

pub async fn get_review_docs(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let sess = match require_gated_api_session(&state, &ctx, &headers, "GET /review/api/docs", false).await {
        Ok(s) => s,
        Err(res) => return res,
    };

    let docs = match state
        .db
        .list_review_documents(
            sess.user.id,
            can_admin(&sess.user.role),
            sess.user.role == ROLE_GUEST,
            sess.user.team_id,
        )
        .await
    {
        Ok(d) => d,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "문서 목록을 불러오지 못했습니다"),
    };
    let teams = state.db.list_active_teams().await.unwrap_or_default();

    no_store_json(
        StatusCode::OK,
        json!({
            "docs": docs,
            "teams": teams,
            "user": {
                "id": sess.user.id,
                "role": sess.user.role,
                "team_id": sess.user.team_id,
                "can_write": sess.user.role != ROLE_GUEST && can_community_write(&sess.user.role),
            }
        }),
    )
}

async fn read_multipart_review_upload(
    multipart: &mut Multipart,
) -> Result<(String, Vec<u8>, Option<String>, String, Option<String>, Option<i64>, String), Response> {
    let mut raw_name: Option<String> = None;
    let mut file_bytes: Vec<u8> = Vec::new();
    let mut title_opt: Option<String> = None;
    let mut description = String::new();
    let mut visibility = "team".to_string();
    let mut team_id: Option<i64> = None;
    let mut change_summary = String::new();

    while let Ok(Some(mut field)) = multipart.next_field().await {
        let name = field.name().unwrap_or("").to_string();
        match name.as_str() {
            "file" => {
                if raw_name.is_some() {
                    return Err(json_err(StatusCode::BAD_REQUEST, "한 번에 하나의 파일만 올릴 수 있습니다"));
                }
                raw_name = field.file_name().map(str::to_string);
                while let Ok(Some(chunk)) = field.chunk().await {
                    if file_bytes.len().saturating_add(chunk.len()) > MAX_REVIEW_UPLOAD_BYTES {
                        return Err(json_err(
                            StatusCode::PAYLOAD_TOO_LARGE,
                            "파일 크기는 50MB 이하여야 합니다",
                        ));
                    }
                    file_bytes.extend_from_slice(&chunk);
                }
            }
            "title" => {
                if let Ok(t) = field.text().await {
                    title_opt = Some(t);
                }
            }
            "description" => {
                if let Ok(t) = field.text().await {
                    description = t.trim().chars().take(1000).collect();
                }
            }
            "visibility" => {
                if let Ok(t) = field.text().await {
                    visibility = t.trim().to_string();
                }
            }
            "team_id" => {
                if let Ok(t) = field.text().await {
                    if let Ok(id) = t.trim().parse::<i64>() {
                        if id > 0 {
                            team_id = Some(id);
                        }
                    }
                }
            }
            "change_summary" => {
                if let Ok(t) = field.text().await {
                    change_summary = t.trim().chars().take(300).collect();
                }
            }
            _ => {}
        }
    }

    let Some(filename) = raw_name else {
        return Err(json_err(StatusCode::BAD_REQUEST, "업로드할 파일(file)이 필요합니다"));
    };
    Ok((
        filename,
        file_bytes,
        title_opt,
        description,
        Some(visibility),
        team_id,
        change_summary,
    ))
}

pub async fn post_review_doc_upload(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    mut multipart: Multipart,
) -> Response {
    let sess = match require_gated_api_session(&state, &ctx, &headers, "POST /review/api/docs", true).await {
        Ok(s) => s,
        Err(res) => return res,
    };
    if sess.user.role == ROLE_GUEST || !can_community_write(&sess.user.role) {
        return json_err(StatusCode::FORBIDDEN, "리뷰 문서를 업로드할 권한이 없습니다");
    }

    let (raw_name, bytes, title_opt, description, vis_opt, team_opt, _summary) =
        match read_multipart_review_upload(&mut multipart).await {
            Ok(v) => v,
            Err(res) => return res,
        };

    let default_vis = if sess.user.team_id.is_some() {
        "team"
    } else {
        "company"
    };
    let requested_vis = vis_opt.as_deref().unwrap_or(default_vis);
    let (visibility, team_id) = match resolve_team_scope(&state, &sess.user, requested_vis, team_opt).await {
        Ok(v) => v,
        Err(msg) => return json_err(StatusCode::BAD_REQUEST, msg),
    };

    let validated = match validate_review_upload(&raw_name, &bytes) {
        Ok(v) => v,
        Err(msg) => return json_err(StatusCode::BAD_REQUEST, msg),
    };

    let doc_public_id = Uuid::new_v4();
    let title = clean_title(title_opt.as_deref().unwrap_or(""), &validated.original_name);
    let storage_dir = state.config.storage_dir.clone();
    let val_clone = validated.clone();

    let prepared = tokio::task::spawn_blocking(move || {
        prepare_review_version_files(&storage_dir, doc_public_id, 1, &val_clone, &bytes)
    })
    .await;

    let (stored_rel_path, render_status, render_note, extracted) = match prepared {
        Ok(Ok(res)) => res,
        Ok(Err(msg)) => return json_err(StatusCode::BAD_REQUEST, msg),
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "문서 처리 중 오류가 발생했습니다"),
    };

    let pages: Vec<NewReviewPageInput> = extracted
        .into_iter()
        .map(|p| NewReviewPageInput {
            page_no: p.page_no,
            label: p.label,
            title: p.title,
            width: p.width,
            height: p.height,
            image_rel_path: p.image_rel_path,
            meta: p.meta,
        })
        .collect();

    let doc_in = NewReviewDocInput {
        public_id: doc_public_id,
        title: &title,
        description: &description,
        visibility: &visibility,
        team_id,
        source_kind: "upload",
        source_ref: None,
        created_by: sess.user.id,
    };
    let ver_in = NewReviewVersionInput {
        file_kind: validated.file_kind,
        original_name: &validated.original_name,
        stored_rel_path: &stored_rel_path,
        sha256: &validated.sha256,
        byte_size: validated.byte_size,
        page_count: pages.len() as i32,
        render_status: &render_status,
        render_note: &render_note,
        change_summary: "초기 버전 업로드",
        created_by: sess.user.id,
    };

    let (doc_row, ver_row) = match state
        .db
        .insert_review_document_with_v1(&doc_in, &ver_in, &pages)
        .await
    {
        Ok(res) => res,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "DB 저장에 실패했습니다"),
    };

    let det = json!({
        "doc_public_id": doc_row.public_id,
        "file_kind": ver_row.file_kind,
        "page_count": ver_row.page_count,
        "visibility": doc_row.visibility,
    });
    write_review_audit(
        &state,
        &ctx,
        &sess.user,
        "review.doc.create",
        Some("review_document"),
        Some(doc_row.id),
        Some(&doc_row.title),
        "allow",
        None,
        Some(&det),
        "문서 리뷰 새 문서 업로드",
    )
    .await;

    no_store_json(
        StatusCode::CREATED,
        json!({ "doc": doc_row, "version": ver_row }),
    )
}

#[derive(Debug, Deserialize)]
pub struct ImportDocBody {
    pub source: String,
    pub file_id: Option<String>,
    pub page_id: Option<String>,
    pub attachment_id: Option<String>,
    pub title: Option<String>,
    pub description: Option<String>,
    pub visibility: Option<String>,
    pub team_id: Option<i64>,
}

pub async fn post_review_doc_import(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Json(body): Json<ImportDocBody>,
) -> Response {
    let sess = match require_gated_api_session(&state, &ctx, &headers, "POST /review/api/docs/import", true).await {
        Ok(s) => s,
        Err(res) => return res,
    };
    if sess.user.role == ROLE_GUEST || !can_community_write(&sess.user.role) {
        return json_err(StatusCode::FORBIDDEN, "리뷰 문서를 가져올 권한이 없습니다");
    }

    let (orig_name, bytes, source_kind, source_ref): (String, Vec<u8>, &'static str, String) =
        match body.source.trim() {
            "tbox" => {
                let Some(fid_str) = body.file_id.as_deref() else {
                    return json_err(StatusCode::BAD_REQUEST, "file_id가 필요합니다");
                };
                let Ok(file_uuid) = Uuid::parse_str(fid_str.trim()) else {
                    return json_err(StatusCode::BAD_REQUEST, "올바르지 않은 file_id입니다");
                };
                let Ok(perms) = load_user_perms(&state, &sess.user.role).await else {
                    return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
                };
                let Ok(Some(file)) = state.db.find_file_by_public_id(file_uuid, false).await else {
                    return json_err(StatusCode::NOT_FOUND, "자료실 파일을 찾을 수 없습니다");
                };
                if !can_read_file_effective(&state, &sess.user, &perms, &file).await.0 {
                    return json_err(StatusCode::FORBIDDEN, "이 자료실 파일에 접근할 권한이 없습니다");
                }
                if file.scan_status == "pending" {
                    return (
                        StatusCode::LOCKED,
                        [(RETRY_AFTER, "5")],
                        Json(json!({ "error": "보안 검사 중입니다. 잠시 후 다시 시도해 주세요." })),
                    )
                        .into_response();
                }
                if file.scan_status != "clean" || file.exec_content {
                    return json_err(StatusCode::FORBIDDEN, "실행 요소가 포함되었거나 위험한 파일은 가져올 수 없습니다");
                }
                if file.size_bytes as usize > MAX_REVIEW_UPLOAD_BYTES {
                    return json_err(StatusCode::PAYLOAD_TOO_LARGE, "리뷰 문서는 50MB 이하여야 합니다");
                }
                let Ok(path) = storage_path_for(&state.config.storage_dir, &file.stored_name) else {
                    return json_err(StatusCode::INTERNAL_SERVER_ERROR, "저장 경로 오류");
                };
                let Ok(bytes) = tokio::fs::read(&path).await else {
                    return json_err(StatusCode::NOT_FOUND, "원본 파일 데이터를 읽을 수 없습니다");
                };
                if sha256_bytes_hex(&bytes) != file.sha256 {
                    return json_err(StatusCode::INTERNAL_SERVER_ERROR, "원본 파일 무결성 확인에 실패했습니다");
                }
                (file.original_name, bytes, "tbox", file.public_id.to_string())
            }
            "community" => {
                let (Some(p_str), Some(a_str)) = (body.page_id.as_deref(), body.attachment_id.as_deref()) else {
                    return json_err(StatusCode::BAD_REQUEST, "page_id와 attachment_id가 필요합니다");
                };
                let (Ok(page_uuid), Ok(att_uuid)) = (Uuid::parse_str(p_str.trim()), Uuid::parse_str(a_str.trim())) else {
                    return json_err(StatusCode::BAD_REQUEST, "올바르지 않은 페이지/첨부 ID입니다");
                };
                let cstate = CommunityState {
                    db: state.db.clone(),
                    config: Arc::new(state.config.clone()),
                };
                let src = match resolve_readable_attachment_for_review(
                    &cstate, &ctx, &sess.user, page_uuid, att_uuid,
                )
                .await
                {
                    Ok(s) => s,
                    Err(res) => return res,
                };
                if src.size_bytes as usize > MAX_REVIEW_UPLOAD_BYTES {
                    return json_err(StatusCode::PAYLOAD_TOO_LARGE, "리뷰 문서는 50MB 이하여야 합니다");
                }
                let Ok(bytes) = tokio::fs::read(&src.disk_path).await else {
                    return json_err(StatusCode::NOT_FOUND, "첨부 파일을 읽을 수 없습니다");
                };
                (
                    src.original_name,
                    bytes,
                    "community",
                    format!("{page_uuid}:{att_uuid}"),
                )
            }
            _ => return json_err(StatusCode::BAD_REQUEST, "지원하지 않는 가져오기 출처입니다"),
        };

    let default_vis = if sess.user.team_id.is_some() {
        "team"
    } else {
        "company"
    };
    let requested_vis = body.visibility.as_deref().unwrap_or(default_vis);
    let (visibility, team_id) = match resolve_team_scope(&state, &sess.user, requested_vis, body.team_id).await {
        Ok(v) => v,
        Err(msg) => return json_err(StatusCode::BAD_REQUEST, msg),
    };

    let validated = match validate_review_upload(&orig_name, &bytes) {
        Ok(v) => v,
        Err(msg) => return json_err(StatusCode::BAD_REQUEST, msg),
    };

    let doc_public_id = Uuid::new_v4();
    let title = clean_title(body.title.as_deref().unwrap_or(""), &validated.original_name);
    let description: String = body
        .description
        .as_deref()
        .unwrap_or("")
        .trim()
        .chars()
        .take(1000)
        .collect();
    let storage_dir = state.config.storage_dir.clone();
    let val_clone = validated.clone();

    let prepared = tokio::task::spawn_blocking(move || {
        prepare_review_version_files(&storage_dir, doc_public_id, 1, &val_clone, &bytes)
    })
    .await;

    let (stored_rel_path, render_status, render_note, extracted) = match prepared {
        Ok(Ok(res)) => res,
        Ok(Err(msg)) => return json_err(StatusCode::BAD_REQUEST, msg),
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "문서 처리 중 오류가 발생했습니다"),
    };

    let pages: Vec<NewReviewPageInput> = extracted
        .into_iter()
        .map(|p| NewReviewPageInput {
            page_no: p.page_no,
            label: p.label,
            title: p.title,
            width: p.width,
            height: p.height,
            image_rel_path: p.image_rel_path,
            meta: p.meta,
        })
        .collect();

    let summary_text = if source_kind == "tbox" {
        "자료실 파일에서 가져오기"
    } else {
        "업무 문서 첨부에서 가져오기"
    };
    let doc_in = NewReviewDocInput {
        public_id: doc_public_id,
        title: &title,
        description: &description,
        visibility: &visibility,
        team_id,
        source_kind,
        source_ref: Some(&source_ref),
        created_by: sess.user.id,
    };
    let ver_in = NewReviewVersionInput {
        file_kind: validated.file_kind,
        original_name: &validated.original_name,
        stored_rel_path: &stored_rel_path,
        sha256: &validated.sha256,
        byte_size: validated.byte_size,
        page_count: pages.len() as i32,
        render_status: &render_status,
        render_note: &render_note,
        change_summary: summary_text,
        created_by: sess.user.id,
    };

    let (doc_row, ver_row) = match state
        .db
        .insert_review_document_with_v1(&doc_in, &ver_in, &pages)
        .await
    {
        Ok(res) => res,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "DB 저장에 실패했습니다"),
    };

    let det = json!({
        "doc_public_id": doc_row.public_id,
        "source_kind": source_kind,
        "source_ref": source_ref,
        "file_kind": ver_row.file_kind,
    });
    write_review_audit(
        &state,
        &ctx,
        &sess.user,
        "review.doc.import",
        Some("review_document"),
        Some(doc_row.id),
        Some(&doc_row.title),
        "allow",
        None,
        Some(&det),
        "기존 MOA 파일에서 리뷰 문서 가져오기",
    )
    .await;

    no_store_json(
        StatusCode::CREATED,
        json!({ "doc": doc_row, "version": ver_row }),
    )
}

async fn resolve_readable_doc(
    state: &AppState,
    user: &UserRow,
    doc_id_str: &str,
) -> Result<ReviewDocRow, Response> {
    let Ok(doc_uuid) = Uuid::parse_str(doc_id_str.trim()) else {
        return Err(json_err(StatusCode::NOT_FOUND, "리뷰 문서를 찾을 수 없습니다"));
    };
    let doc = match state.db.find_review_doc_by_public_id(doc_uuid).await {
        Ok(Some(d)) => d,
        Ok(None) => return Err(json_err(StatusCode::NOT_FOUND, "리뷰 문서를 찾을 수 없습니다")),
        Err(_) => return Err(json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류")),
    };
    if !can_read_doc(user, &doc) {
        return Err(json_err(StatusCode::FORBIDDEN, "권한이 없습니다"));
    }
    Ok(doc)
}

#[derive(Debug, Deserialize)]
pub struct DocDetailQuery {
    pub version_no: Option<i32>,
}

pub async fn get_review_doc_detail(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Path(doc_id): Path<String>,
    Query(q): Query<DocDetailQuery>,
) -> Response {
    let sess = match require_gated_api_session(&state, &ctx, &headers, "GET /review/api/docs/{id}", false).await {
        Ok(s) => s,
        Err(res) => return res,
    };
    let doc = match resolve_readable_doc(&state, &sess.user, &doc_id).await {
        Ok(d) => d,
        Err(res) => return res,
    };

    let target_ver_no = q.version_no.unwrap_or(doc.current_version);
    let versions = state.db.list_review_versions(doc.id).await.unwrap_or_default();
    let Ok(Some(active_version)) = state.db.find_review_version(doc.id, target_ver_no).await else {
        return json_err(StatusCode::NOT_FOUND, "요청한 버전을 찾을 수 없습니다");
    };
    let pages = state
        .db
        .list_review_pages(active_version.id)
        .await
        .unwrap_or_default();
    let edit_logs = state.db.list_review_edit_logs(doc.id).await.unwrap_or_default();
    let teams = state.db.list_active_teams().await.unwrap_or_default();

    no_store_json(
        StatusCode::OK,
        json!({
            "doc": doc,
            "versions": versions,
            "active_version": active_version,
            "pages": pages,
            "edit_logs": edit_logs,
            "teams": teams,
            "can_edit": can_edit_doc(&sess.user, &doc),
            "can_manage": can_manage_doc(&sess.user, &doc),
        }),
    )
}

#[derive(Debug, Deserialize)]
pub struct PatchDocBody {
    pub title: Option<String>,
    pub description: Option<String>,
    pub visibility: Option<String>,
    pub team_id: Option<i64>,
}

pub async fn patch_review_doc(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Path(doc_id): Path<String>,
    Json(body): Json<PatchDocBody>,
) -> Response {
    let sess = match require_gated_api_session(&state, &ctx, &headers, "PATCH /review/api/docs/{id}", true).await {
        Ok(s) => s,
        Err(res) => return res,
    };
    let doc = match resolve_readable_doc(&state, &sess.user, &doc_id).await {
        Ok(d) => d,
        Err(res) => return res,
    };
    if !can_manage_doc(&sess.user, &doc) {
        return json_err(StatusCode::FORBIDDEN, "문서 설정은 작성자 또는 관리자만 바꿀 수 있습니다");
    }

    let next_title = match body.title {
        Some(ref t) => clean_title(t, &doc.title),
        None => doc.title.clone(),
    };
    let next_desc = match body.description {
        Some(ref d) => d.trim().chars().take(1000).collect(),
        None => doc.description.clone(),
    };
    let vis_req = body.visibility.as_deref().unwrap_or(&doc.visibility);
    let team_req = body.team_id.or(doc.team_id);
    let (next_vis, next_team) = match resolve_team_scope(&state, &sess.user, vis_req, team_req).await {
        Ok(v) => v,
        Err(msg) => return json_err(StatusCode::BAD_REQUEST, msg),
    };

    if state
        .db
        .update_review_document(doc.id, &next_title, &next_desc, &next_vis, next_team)
        .await
        .is_err()
    {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "문서 정보 수정 실패");
    }
    let updated = state
        .db
        .find_review_doc_by_public_id(doc.public_id)
        .await
        .ok()
        .flatten();
    write_review_audit(
        &state,
        &ctx,
        &sess.user,
        "review.doc.update",
        Some("review_document"),
        Some(doc.id),
        Some(&next_title),
        "allow",
        None,
        None,
        "문서 리뷰 메타데이터 수정",
    )
    .await;

    no_store_json(StatusCode::OK, json!({ "doc": updated }))
}

pub async fn delete_review_doc(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Path(doc_id): Path<String>,
) -> Response {
    let sess = match require_gated_api_session(&state, &ctx, &headers, "DELETE /review/api/docs/{id}", true).await {
        Ok(s) => s,
        Err(res) => return res,
    };
    let doc = match resolve_readable_doc(&state, &sess.user, &doc_id).await {
        Ok(d) => d,
        Err(res) => return res,
    };
    if !can_manage_doc(&sess.user, &doc) {
        return json_err(StatusCode::FORBIDDEN, "문서를 보관할 권한이 없습니다");
    }

    match state.db.archive_review_document(doc.id).await {
        Ok(true) => {
            write_review_audit(
                &state,
                &ctx,
                &sess.user,
                "review.doc.archive",
                Some("review_document"),
                Some(doc.id),
                Some(&doc.title),
                "allow",
                None,
                None,
                "문서 리뷰 보관 처리",
            )
            .await;
            no_store_json(StatusCode::OK, json!({ "archived": true }))
        }
        _ => json_err(StatusCode::NOT_FOUND, "이미 보관되었거나 찾을 수 없습니다"),
    }
}

pub async fn post_review_version(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Path(doc_id): Path<String>,
    mut multipart: Multipart,
) -> Response {
    let sess = match require_gated_api_session(&state, &ctx, &headers, "POST /review/api/docs/{id}/versions", true).await {
        Ok(s) => s,
        Err(res) => return res,
    };
    let doc = match resolve_readable_doc(&state, &sess.user, &doc_id).await {
        Ok(d) => d,
        Err(res) => return res,
    };
    if !can_edit_doc(&sess.user, &doc) {
        return json_err(StatusCode::FORBIDDEN, "새 버전을 올릴 권한이 없습니다");
    }

    let (raw_name, bytes, _title, _desc, _vis, _team, change_summary) =
        match read_multipart_review_upload(&mut multipart).await {
            Ok(v) => v,
            Err(res) => return res,
        };
    let validated = match validate_review_upload(&raw_name, &bytes) {
        Ok(v) => v,
        Err(msg) => return json_err(StatusCode::BAD_REQUEST, msg),
    };
    let next_ver = match state.db.next_review_version_number(doc.id).await {
        Ok(v) => v,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "버전 번호 할당 실패"),
    };

    let storage_dir = state.config.storage_dir.clone();
    let doc_uuid = doc.public_id;
    let val_clone = validated.clone();
    let prepared = tokio::task::spawn_blocking(move || {
        prepare_review_version_files(&storage_dir, doc_uuid, next_ver, &val_clone, &bytes)
    })
    .await;

    let (stored_rel_path, render_status, render_note, extracted) = match prepared {
        Ok(Ok(res)) => res,
        Ok(Err(msg)) => return json_err(StatusCode::BAD_REQUEST, msg),
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "문서 처리 중 오류가 발생했습니다"),
    };

    let pages: Vec<NewReviewPageInput> = extracted
        .into_iter()
        .map(|p| NewReviewPageInput {
            page_no: p.page_no,
            label: p.label,
            title: p.title,
            width: p.width,
            height: p.height,
            image_rel_path: p.image_rel_path,
            meta: p.meta,
        })
        .collect();
    let summary_text = if change_summary.trim().is_empty() {
        format!("v{next_ver} 새 파일 업로드")
    } else {
        change_summary
    };
    let ver_in = NewReviewVersionInput {
        file_kind: validated.file_kind,
        original_name: &validated.original_name,
        stored_rel_path: &stored_rel_path,
        sha256: &validated.sha256,
        byte_size: validated.byte_size,
        page_count: pages.len() as i32,
        render_status: &render_status,
        render_note: &render_note,
        change_summary: &summary_text,
        created_by: sess.user.id,
    };

    let ver_row = match state
        .db
        .insert_next_review_version(doc.id, next_ver, &ver_in, &pages, None)
        .await
    {
        Ok(v) => v,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "새 버전 DB 저장 실패"),
    };

    write_review_audit(
        &state,
        &ctx,
        &sess.user,
        "review.version.create",
        Some("review_document"),
        Some(doc.id),
        Some(&doc.title),
        "allow",
        None,
        Some(&json!({ "version_no": ver_row.version_no, "file_kind": ver_row.file_kind })),
        "문서 리뷰 새 버전 업로드",
    )
    .await;

    no_store_json(StatusCode::CREATED, json!({ "version": ver_row }))
}

#[derive(Debug, Deserialize)]
pub struct RawHtmlQuery {
    pub page: Option<i32>,
}

pub async fn get_review_raw_html(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Path((doc_id, ver)): Path<(String, i32)>,
    Query(q): Query<RawHtmlQuery>,
) -> Response {
    let sess = match require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "GET /review/api/docs/{id}/versions/{ver}/raw-html",
        false,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    let doc = match resolve_readable_doc(&state, &sess.user, &doc_id).await {
        Ok(d) => d,
        Err(res) => return res,
    };
    let Ok(Some(ver_row)) = state.db.find_review_version(doc.id, ver).await else {
        return json_err(StatusCode::NOT_FOUND, "버전을 찾을 수 없습니다");
    };
    if ver_row.file_kind != "html" {
        return json_err(StatusCode::BAD_REQUEST, "HTML 문서가 아닙니다");
    }
    let Ok(path) = safe_review_resolve(&state.config.storage_dir, &ver_row.stored_rel_path) else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "저장 경로 오류");
    };
    let Ok(raw_bytes) = tokio::fs::read(&path).await else {
        return json_err(StatusCode::NOT_FOUND, "HTML 원본을 읽을 수 없습니다");
    };

    let sliced = raw_bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&raw_bytes);
    let Ok(html_src) = std::str::from_utf8(sliced) else {
        return json_err(StatusCode::BAD_REQUEST, "UTF-8 HTML이 아닙니다");
    };
    let sanitized = sanitize_uploaded_html(html_src);
    let rendered = match q.page {
        Some(p) if p >= 1 => render_single_html_slide(&sanitized, p),
        _ => sanitized,
    };
    let bytes = rendered.into_bytes();

    let len = bytes.len();
    let mut res = Response::new(Body::from(bytes));
    *res.status_mut() = StatusCode::OK;
    let h = res.headers_mut();
    h.insert(CONTENT_TYPE, HeaderValue::from_static("text/html; charset=utf-8"));
    h.insert(
        CONTENT_LENGTH,
        HeaderValue::from_str(&len.to_string()).unwrap_or_else(|_| HeaderValue::from_static("0")),
    );
    h.insert(
        CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(RAW_HTML_SANDBOX_CSP),
    );
    h.insert(X_FRAME_OPTIONS, HeaderValue::from_static("SAMEORIGIN"));
    h.insert(X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    h.insert(REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    h.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    res
}

pub async fn get_review_version_source(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Path((doc_id, ver)): Path<(String, i32)>,
) -> Response {
    let sess = match require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "GET /review/api/docs/{id}/versions/{ver}/source",
        false,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    let doc = match resolve_readable_doc(&state, &sess.user, &doc_id).await {
        Ok(d) => d,
        Err(res) => return res,
    };
    let Ok(Some(ver_row)) = state.db.find_review_version(doc.id, ver).await else {
        return json_err(StatusCode::NOT_FOUND, "버전을 찾을 수 없습니다");
    };
    if !matches!(ver_row.file_kind.as_str(), "pdf" | "image") {
        return json_err(StatusCode::BAD_REQUEST, "인라인 미리보기는 PDF/이미지만 지원합니다");
    }
    let Ok(path) = safe_review_resolve(&state.config.storage_dir, &ver_row.stored_rel_path) else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "저장 경로 오류");
    };
    let Ok(bytes) = tokio::fs::read(&path).await else {
        return json_err(StatusCode::NOT_FOUND, "원본 파일을 찾을 수 없습니다");
    };

    let len = bytes.len();
    let mime = mime_for_rel_path(&ver_row.stored_rel_path);
    let mut res = Response::new(Body::from(bytes));
    *res.status_mut() = StatusCode::OK;
    let h = res.headers_mut();
    h.insert(CONTENT_TYPE, HeaderValue::from_static(mime));
    h.insert(
        CONTENT_LENGTH,
        HeaderValue::from_str(&len.to_string()).unwrap_or_else(|_| HeaderValue::from_static("0")),
    );
    if let Ok(v) = HeaderValue::from_str(&content_disposition("inline", &ver_row.original_name)) {
        h.insert(CONTENT_DISPOSITION, v);
    }
    h.insert(
        CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("default-src 'none'; object-src 'self'; frame-ancestors 'self'"),
    );
    h.insert(X_FRAME_OPTIONS, HeaderValue::from_static("SAMEORIGIN"));
    h.insert(X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    h.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    res
}

pub async fn get_review_version_download(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Path((doc_id, ver)): Path<(String, i32)>,
) -> Response {
    let sess = match require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "GET /review/api/docs/{id}/versions/{ver}/download",
        false,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    let doc = match resolve_readable_doc(&state, &sess.user, &doc_id).await {
        Ok(d) => d,
        Err(res) => return res,
    };
    let Ok(Some(ver_row)) = state.db.find_review_version(doc.id, ver).await else {
        return json_err(StatusCode::NOT_FOUND, "버전을 찾을 수 없습니다");
    };
    let Ok(path) = safe_review_resolve(&state.config.storage_dir, &ver_row.stored_rel_path) else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "저장 경로 오류");
    };
    let Ok(raw_bytes) = tokio::fs::read(&path).await else {
        return json_err(StatusCode::NOT_FOUND, "파일을 읽을 수 없습니다");
    };
    let bytes = if ver_row.file_kind == "html" {
        let sliced = raw_bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&raw_bytes);
        match std::str::from_utf8(sliced) {
            Ok(txt) => sanitize_uploaded_html(txt).into_bytes(),
            Err(_) => raw_bytes,
        }
    } else {
        raw_bytes
    };

    let len = bytes.len();
    let dl_name = if let Some((stem, ext)) = ver_row.original_name.rsplit_once('.') {
        format!("{stem}_v{}.{ext}", ver_row.version_no)
    } else {
        format!("{}_v{}", ver_row.original_name, ver_row.version_no)
    };
    let mut res = Response::new(Body::from(bytes));
    *res.status_mut() = StatusCode::OK;
    let h = res.headers_mut();
    h.insert(
        CONTENT_TYPE,
        HeaderValue::from_static("application/octet-stream"),
    );
    h.insert(
        CONTENT_LENGTH,
        HeaderValue::from_str(&len.to_string()).unwrap_or_else(|_| HeaderValue::from_static("0")),
    );
    if let Ok(v) = HeaderValue::from_str(&content_disposition("attachment", &dl_name)) {
        h.insert(CONTENT_DISPOSITION, v);
    }
    h.insert(X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    h.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    res
}

#[derive(Debug, Deserialize)]
pub struct ReportQuery {
    pub format: Option<String>,
    pub download: Option<String>,
}

pub async fn get_review_version_report(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Path((doc_id, ver)): Path<(String, i32)>,
    Query(q): Query<ReportQuery>,
) -> Response {
    let sess = match require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "GET /review/api/docs/{id}/versions/{ver}/report",
        false,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    let doc = match resolve_readable_doc(&state, &sess.user, &doc_id).await {
        Ok(d) => d,
        Err(res) => return res,
    };
    let Ok(Some(ver_row)) = state.db.find_review_version(doc.id, ver).await else {
        return json_err(StatusCode::NOT_FOUND, "버전을 찾을 수 없습니다");
    };
    let pages = state.db.list_review_pages(ver_row.id).await.unwrap_or_default();
    let comments = state.db.list_version_comments(ver_row.id).await.unwrap_or_default();
    let edit_logs = state.db.list_review_edit_logs(doc.id).await.unwrap_or_default();

    let (md, html) = build_review_report_outputs(&doc, &ver_row, &pages, &comments, &edit_logs);
    let fmt = q.format.as_deref().unwrap_or("json");
    let dl = q.download.as_deref() == Some("1");

    match fmt {
        "md" => {
            let bytes = md.into_bytes();
            let len = bytes.len();
            let mut res = Response::new(Body::from(bytes));
            *res.status_mut() = StatusCode::OK;
            let h = res.headers_mut();
            h.insert(CONTENT_TYPE, HeaderValue::from_static("text/markdown; charset=utf-8"));
            h.insert(
                CONTENT_LENGTH,
                HeaderValue::from_str(&len.to_string()).unwrap_or_else(|_| HeaderValue::from_static("0")),
            );
            if dl {
                let name = format!("review_report_v{}.md", ver_row.version_no);
                if let Ok(v) = HeaderValue::from_str(&content_disposition("attachment", &name)) {
                    h.insert(CONTENT_DISPOSITION, v);
                }
            }
            h.insert(X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
            h.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
            res
        }
        "html" => {
            let bytes = html.into_bytes();
            let len = bytes.len();
            let mut res = Response::new(Body::from(bytes));
            *res.status_mut() = StatusCode::OK;
            let h = res.headers_mut();
            h.insert(CONTENT_TYPE, HeaderValue::from_static("text/html; charset=utf-8"));
            h.insert(
                CONTENT_LENGTH,
                HeaderValue::from_str(&len.to_string()).unwrap_or_else(|_| HeaderValue::from_static("0")),
            );
            let name = format!("review_report_v{}.html", ver_row.version_no);
            if let Ok(v) = HeaderValue::from_str(&content_disposition("attachment", &name)) {
                h.insert(CONTENT_DISPOSITION, v);
            }
            h.insert(
                CONTENT_SECURITY_POLICY,
                HeaderValue::from_static("sandbox; default-src 'none'; style-src 'unsafe-inline'; frame-ancestors 'none'"),
            );
            h.insert(X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
            h.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
            res
        }
        _ => no_store_json(
            StatusCode::OK,
            json!({
                "version_no": ver_row.version_no,
                "markdown": md,
                "total_pages": pages.len(),
            }),
        ),
    }
}

pub async fn get_review_page_image(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Path((doc_id, ver, num)): Path<(String, i32, i32)>,
) -> Response {
    let sess = match require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "GET /review/api/docs/{id}/versions/{ver}/pages/{num}/image",
        false,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    let doc = match resolve_readable_doc(&state, &sess.user, &doc_id).await {
        Ok(d) => d,
        Err(res) => return res,
    };
    let Ok(Some(ver_row)) = state.db.find_review_version(doc.id, ver).await else {
        return json_err(StatusCode::NOT_FOUND, "버전을 찾을 수 없습니다");
    };
    let Ok(Some(page)) = state.db.find_review_page(ver_row.id, num).await else {
        return json_err(StatusCode::NOT_FOUND, "페이지를 찾을 수 없습니다");
    };
    let Some(rel) = page.image_rel_path.as_deref() else {
        return json_err(StatusCode::NOT_FOUND, "이 페이지는 배경 이미지가 없습니다");
    };
    let Ok(path) = safe_review_resolve(&state.config.storage_dir, rel) else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "이미지 경로 오류");
    };
    let Ok(bytes) = tokio::fs::read(&path).await else {
        return json_err(StatusCode::NOT_FOUND, "이미지 파일을 찾을 수 없습니다");
    };

    let len = bytes.len();
    let mime = mime_for_rel_path(rel);
    let mut res = Response::new(Body::from(bytes));
    *res.status_mut() = StatusCode::OK;
    let h = res.headers_mut();
    h.insert(CONTENT_TYPE, HeaderValue::from_static(mime));
    h.insert(
        CONTENT_LENGTH,
        HeaderValue::from_str(&len.to_string()).unwrap_or_else(|_| HeaderValue::from_static("0")),
    );
    h.insert(X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    h.insert(CACHE_CONTROL, HeaderValue::from_static("private, max-age=300"));
    res
}

pub async fn get_review_page_blocks(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Path((doc_id, ver, num)): Path<(String, i32, i32)>,
) -> Response {
    let sess = match require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "GET /review/api/docs/{id}/versions/{ver}/pages/{num}/blocks",
        false,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    let doc = match resolve_readable_doc(&state, &sess.user, &doc_id).await {
        Ok(d) => d,
        Err(res) => return res,
    };
    let Ok(Some(ver_row)) = state.db.find_review_version(doc.id, ver).await else {
        return json_err(StatusCode::NOT_FOUND, "버전을 찾을 수 없습니다");
    };
    if ver_row.file_kind != "html" {
        return json_err(StatusCode::BAD_REQUEST, "문구 직접 수정은 HTML 문서만 지원합니다");
    }
    let Ok(Some(_page)) = state.db.find_review_page(ver_row.id, num).await else {
        return json_err(StatusCode::NOT_FOUND, "페이지를 찾을 수 없습니다");
    };
    let Ok(path) = safe_review_resolve(&state.config.storage_dir, &ver_row.stored_rel_path) else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "저장 경로 오류");
    };
    let Ok(bytes) = tokio::fs::read(&path).await else {
        return json_err(StatusCode::NOT_FOUND, "HTML 파일을 읽을 수 없습니다");
    };
    let sliced = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes);
    let Ok(html_src) = std::str::from_utf8(sliced) else {
        return json_err(StatusCode::BAD_REQUEST, "UTF-8 HTML이 아닙니다");
    };

    match extract_html_page_blocks(html_src, num) {
        Ok(blocks) => no_store_json(
            StatusCode::OK,
            json!({ "page_no": num, "blocks": blocks }),
        ),
        Err(msg) => json_err(StatusCode::BAD_REQUEST, msg),
    }
}

#[derive(Debug, Deserialize)]
pub struct PatchBlocksBody {
    pub save_mode: String,
    pub change_summary: Option<String>,
    pub edits: Vec<HtmlBlockPatchInput>,
}

pub async fn patch_review_page_blocks(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Path((doc_id, ver, num)): Path<(String, i32, i32)>,
    Json(body): Json<PatchBlocksBody>,
) -> Response {
    let sess = match require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "PATCH /review/api/docs/{id}/versions/{ver}/pages/{num}/blocks",
        true,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    let doc = match resolve_readable_doc(&state, &sess.user, &doc_id).await {
        Ok(d) => d,
        Err(res) => return res,
    };
    if !can_edit_doc(&sess.user, &doc) {
        return json_err(StatusCode::FORBIDDEN, "HTML 문구를 수정할 권한이 없습니다");
    }
    if !matches!(body.save_mode.as_str(), "in_place" | "new_version") {
        return json_err(StatusCode::BAD_REQUEST, "save_mode는 in_place 또는 new_version이어야 합니다");
    }
    let Ok(Some(ver_row)) = state.db.find_review_version(doc.id, ver).await else {
        return json_err(StatusCode::NOT_FOUND, "버전을 찾을 수 없습니다");
    };
    if ver_row.file_kind != "html" {
        return json_err(StatusCode::BAD_REQUEST, "문구 직접 수정은 HTML 문서만 지원합니다");
    }
    let Ok(Some(page)) = state.db.find_review_page(ver_row.id, num).await else {
        return json_err(StatusCode::NOT_FOUND, "페이지를 찾을 수 없습니다");
    };
    let Ok(path) = safe_review_resolve(&state.config.storage_dir, &ver_row.stored_rel_path) else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "저장 경로 오류");
    };
    let Ok(bytes) = tokio::fs::read(&path).await else {
        return json_err(StatusCode::NOT_FOUND, "HTML 파일을 읽을 수 없습니다");
    };
    let has_bom = bytes.starts_with(b"\xef\xbb\xbf");
    let sliced = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes);
    let Ok(html_src) = std::str::from_utf8(sliced) else {
        return json_err(StatusCode::BAD_REQUEST, "UTF-8 HTML이 아닙니다");
    };

    let (updated_html, diffs, new_page_title) = match apply_html_block_edits(html_src, num, &body.edits) {
        Ok(res) => res,
        Err(msg) => return json_err(StatusCode::BAD_REQUEST, msg),
    };

    let mut out_bytes = Vec::with_capacity(updated_html.len() + 3);
    if has_bom {
        out_bytes.extend_from_slice(b"\xef\xbb\xbf");
    }
    out_bytes.extend_from_slice(updated_html.as_bytes());
    let new_sha256 = sha256_bytes_hex(&out_bytes);
    let new_byte_size = out_bytes.len() as i64;
    let diff_count = diffs.len();
    let diff_json = serde_json::to_value(&diffs).unwrap_or_else(|_| json!([]));
    let summary = body
        .change_summary
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.chars().take(300).collect::<String>())
        .unwrap_or_else(|| format!("p.{num} 문구 {diff_count}곳 수정"));

    if body.save_mode == "new_version" {
        let next_ver = match state.db.next_review_version_number(doc.id).await {
            Ok(v) => v,
            Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "새 버전 번호 할당 실패"),
        };
        let validated = match validate_review_upload(&ver_row.original_name, &out_bytes) {
            Ok(v) => v,
            Err(msg) => return json_err(StatusCode::BAD_REQUEST, msg),
        };
        let storage_dir = state.config.storage_dir.clone();
        let doc_uuid = doc.public_id;
        let val_clone = validated.clone();
        let prepared = tokio::task::spawn_blocking(move || {
            prepare_review_version_files(&storage_dir, doc_uuid, next_ver, &val_clone, &out_bytes)
        })
        .await;
        let (stored_rel_path, render_status, render_note, extracted) = match prepared {
            Ok(Ok(res)) => res,
            Ok(Err(msg)) => return json_err(StatusCode::BAD_REQUEST, msg),
            Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "HTML 새 버전 생성 오류"),
        };
        let pages: Vec<NewReviewPageInput> = extracted
            .into_iter()
            .map(|p| NewReviewPageInput {
                page_no: p.page_no,
                label: p.label,
                title: p.title,
                width: p.width,
                height: p.height,
                image_rel_path: p.image_rel_path,
                meta: p.meta,
            })
            .collect();
        let ver_in = NewReviewVersionInput {
            file_kind: "html",
            original_name: &ver_row.original_name,
            stored_rel_path: &stored_rel_path,
            sha256: &new_sha256,
            byte_size: new_byte_size,
            page_count: pages.len() as i32,
            render_status: &render_status,
            render_note: &render_note,
            change_summary: &summary,
            created_by: sess.user.id,
        };
        let new_ver = match state
            .db
            .insert_next_review_version(
                doc.id,
                next_ver,
                &ver_in,
                &pages,
                Some((ver, num, diff_json, &summary)),
            )
            .await
        {
            Ok(v) => v,
            Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "새 버전 DB 저장 실패"),
        };

        write_review_audit(
            &state,
            &ctx,
            &sess.user,
            "review.html.edit",
            Some("review_document"),
            Some(doc.id),
            Some(&doc.title),
            "allow",
            None,
            Some(&json!({ "mode": "new_version", "from": ver, "to": new_ver.version_no, "page_no": num })),
            "HTML 슬라이드 문구 수정 후 새 버전 생성",
        )
        .await;

        return no_store_json(
            StatusCode::OK,
            json!({ "mode": "new_version", "version": new_ver, "diffs": diffs }),
        );
    }

    if atomic_write_review_file(&path, &out_bytes).is_err() {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "수정된 HTML 저장 실패");
    }
    if state
        .db
        .update_version_html_in_place(
            doc.id,
            ver_row.id,
            ver_row.version_no,
            page.id,
            page.page_no,
            &new_sha256,
            new_byte_size,
            new_page_title.as_deref(),
            sess.user.id,
            &diff_json,
            &summary,
        )
        .await
        .is_err()
    {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "HTML 수정 로그 저장 실패");
    }

    write_review_audit(
        &state,
        &ctx,
        &sess.user,
        "review.html.edit",
        Some("review_document"),
        Some(doc.id),
        Some(&doc.title),
        "allow",
        None,
        Some(&json!({ "mode": "in_place", "version_no": ver_row.version_no, "page_no": num })),
        "HTML 슬라이드 문구 직접 수정",
    )
    .await;

    no_store_json(
        StatusCode::OK,
        json!({
            "mode": "in_place",
            "version_no": ver_row.version_no,
            "diffs": diffs,
            "sha256": new_sha256,
        }),
    )
}

#[derive(Debug, Deserialize)]
pub struct ElementsQuery {
    pub since_seq: Option<i64>,
}

pub async fn get_review_page_elements(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Path((doc_id, ver, num)): Path<(String, i32, i32)>,
    Query(q): Query<ElementsQuery>,
) -> Response {
    let sess = match require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "GET /review/api/docs/{id}/versions/{ver}/pages/{num}/elements",
        false,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    let doc = match resolve_readable_doc(&state, &sess.user, &doc_id).await {
        Ok(d) => d,
        Err(res) => return res,
    };
    let Ok(Some(ver_row)) = state.db.find_review_version(doc.id, ver).await else {
        return json_err(StatusCode::NOT_FOUND, "버전을 찾을 수 없습니다");
    };
    let Ok(Some(page)) = state.db.find_review_page(ver_row.id, num).await else {
        return json_err(StatusCode::NOT_FOUND, "페이지를 찾을 수 없습니다");
    };
    let elements = match state.db.list_review_elements(page.id, q.since_seq).await {
        Ok(e) => e,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "주석 조회 실패"),
    };

    no_store_json(
        StatusCode::OK,
        json!({
            "page_public_id": page.public_id,
            "last_seq": page.last_seq,
            "elements": elements,
        }),
    )
}

#[derive(Debug, Deserialize)]
pub struct PostElementsBody {
    pub elements: Vec<Value>,
}

pub async fn post_review_page_elements(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Path((doc_id, ver, num)): Path<(String, i32, i32)>,
    Json(body): Json<PostElementsBody>,
) -> Response {
    let sess = match require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "POST /review/api/docs/{id}/versions/{ver}/pages/{num}/elements",
        true,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    let doc = match resolve_readable_doc(&state, &sess.user, &doc_id).await {
        Ok(d) => d,
        Err(res) => return res,
    };
    if !can_edit_doc(&sess.user, &doc) {
        return json_err(StatusCode::FORBIDDEN, "주석을 저장할 권한이 없습니다");
    }
    let Ok(Some(ver_row)) = state.db.find_review_version(doc.id, ver).await else {
        return json_err(StatusCode::NOT_FOUND, "버전을 찾을 수 없습니다");
    };
    let Ok(Some(page)) = state.db.find_review_page(ver_row.id, num).await else {
        return json_err(StatusCode::NOT_FOUND, "페이지를 찾을 수 없습니다");
    };

    let sanitized = match sanitize_review_elements_batch(&body.elements) {
        Ok(v) => v,
        Err(msg) => return json_err(StatusCode::BAD_REQUEST, msg),
    };
    let inputs: Vec<UpsertReviewElementInput> = sanitized
        .into_iter()
        .map(|el| UpsertReviewElementInput {
            element_id: el.element_id,
            el_type: el.el_type,
            version: el.version,
            version_nonce: el.version_nonce,
            is_deleted: el.is_deleted,
            data: el.data,
        })
        .collect();

    let (last_seq, accepted, conflicts) = match state
        .db
        .upsert_review_elements(doc.id, page.id, sess.user.id, &inputs)
        .await
    {
        Ok(r) => r,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "주석 저장 실패"),
    };

    no_store_json(
        StatusCode::OK,
        json!({
            "last_seq": last_seq,
            "accepted": accepted,
            "conflicts": conflicts,
        }),
    )
}

#[derive(Serialize)]
struct ReviewRelayTicketPayload<'a> {
    v: u8,
    origin: &'a str,
    exp: i64,
    room: String,
    uid: i64,
    name: &'a str,
    draw: bool,
    nonce: String,
}

pub async fn post_review_relay_ticket(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Path((doc_id, ver, num)): Path<(String, i32, i32)>,
) -> Response {
    let sess = match require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "POST /review/api/docs/{id}/versions/{ver}/pages/{num}/relay-ticket",
        true,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    let doc = match resolve_readable_doc(&state, &sess.user, &doc_id).await {
        Ok(d) => d,
        Err(res) => return res,
    };
    let Ok(Some(ver_row)) = state.db.find_review_version(doc.id, ver).await else {
        return json_err(StatusCode::NOT_FOUND, "버전을 찾을 수 없습니다");
    };
    let Ok(Some(page)) = state.db.find_review_page(ver_row.id, num).await else {
        return json_err(StatusCode::NOT_FOUND, "페이지를 찾을 수 없습니다");
    };

    let Some(secret) = state.config.whiteboard_relay_secret.as_deref() else {
        return no_store_json(StatusCode::OK, json!({ "available": false }));
    };
    if secret.len() < 32 {
        return no_store_json(StatusCode::OK, json!({ "available": false }));
    }

    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;
    let display_name: String = sess
        .user
        .display_name
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(&sess.user.username)
        .chars()
        .take(80)
        .collect();
    let draw = can_edit_doc(&sess.user, &doc);
    let room = page.public_id.hyphenated().to_string();
    let nonce = Uuid::new_v4().simple().to_string();

    let payload = ReviewRelayTicketPayload {
        v: 1,
        origin: &state.config.app_url,
        exp: now + 60,
        room: room.clone(),
        uid: sess.user.id,
        name: &display_name,
        draw,
        nonce,
    };

    let Ok(raw_json) = serde_json::to_vec(&payload) else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "티켓 생성 실패");
    };
    let encoded = URL_SAFE_NO_PAD.encode(raw_json);
    let Ok(mut mac) = HmacSha256::new_from_slice(secret.as_bytes()) else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "티켓 서명 실패");
    };
    mac.update(encoded.as_bytes());
    let sig = hex::encode(mac.finalize().into_bytes());
    let ticket = format!("{encoded}.{sig}");

    no_store_json(
        StatusCode::OK,
        json!({
            "available": true,
            "url": "/community/whiteboard-relay",
            "ticket": ticket,
            "room": room,
            "draw": draw,
            "expires_in": 60,
        }),
    )
}

#[derive(Debug, Deserialize)]
pub struct PatchPageMetaBody {
    pub review_status: String,
    pub tags: Option<Vec<String>>,
}

pub async fn patch_review_page_meta(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Path((doc_id, ver, num)): Path<(String, i32, i32)>,
    Json(body): Json<PatchPageMetaBody>,
) -> Response {
    let sess = match require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "PATCH /review/api/docs/{id}/versions/{ver}/pages/{num}/meta",
        true,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    let doc = match resolve_readable_doc(&state, &sess.user, &doc_id).await {
        Ok(d) => d,
        Err(res) => return res,
    };
    if !can_edit_doc(&sess.user, &doc) {
        return json_err(StatusCode::FORBIDDEN, "페이지 상태를 바꿀 권한이 없습니다");
    }
    if !is_valid_review_status(body.review_status.trim()) {
        return json_err(StatusCode::BAD_REQUEST, "허용되지 않는 리뷰 상태입니다");
    }
    let Ok(Some(ver_row)) = state.db.find_review_version(doc.id, ver).await else {
        return json_err(StatusCode::NOT_FOUND, "버전을 찾을 수 없습니다");
    };
    let Ok(Some(page)) = state.db.find_review_page(ver_row.id, num).await else {
        return json_err(StatusCode::NOT_FOUND, "페이지를 찾을 수 없습니다");
    };

    let next_tags = match body.tags {
        Some(ref list) => Value::from(clean_tags(list)),
        None => page.tags.clone(),
    };
    if state
        .db
        .update_review_page_meta(doc.id, page.id, body.review_status.trim(), &next_tags)
        .await
        .is_err()
    {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "페이지 상태 저장 실패");
    }
    let updated = state.db.find_review_page(ver_row.id, num).await.ok().flatten();
    no_store_json(StatusCode::OK, json!({ "page": updated }))
}

pub async fn get_review_page_comments(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Path((doc_id, ver, num)): Path<(String, i32, i32)>,
) -> Response {
    let sess = match require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "GET /review/api/docs/{id}/versions/{ver}/pages/{num}/comments",
        false,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    let doc = match resolve_readable_doc(&state, &sess.user, &doc_id).await {
        Ok(d) => d,
        Err(res) => return res,
    };
    let Ok(Some(ver_row)) = state.db.find_review_version(doc.id, ver).await else {
        return json_err(StatusCode::NOT_FOUND, "버전을 찾을 수 없습니다");
    };
    let Ok(Some(page)) = state.db.find_review_page(ver_row.id, num).await else {
        return json_err(StatusCode::NOT_FOUND, "페이지를 찾을 수 없습니다");
    };
    let comments = state.db.list_review_comments(page.id).await.unwrap_or_default();
    no_store_json(StatusCode::OK, json!({ "comments": comments }))
}

#[derive(Debug, Deserialize)]
pub struct PostCommentBody {
    pub parent_id: Option<i64>,
    pub body: String,
    pub tags: Option<Vec<String>>,
}

pub async fn post_review_page_comment(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Path((doc_id, ver, num)): Path<(String, i32, i32)>,
    Json(req): Json<PostCommentBody>,
) -> Response {
    let sess = match require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "POST /review/api/docs/{id}/versions/{ver}/pages/{num}/comments",
        true,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    let doc = match resolve_readable_doc(&state, &sess.user, &doc_id).await {
        Ok(d) => d,
        Err(res) => return res,
    };
    if !can_edit_doc(&sess.user, &doc) {
        return json_err(StatusCode::FORBIDDEN, "코멘트를 남길 권한이 없습니다");
    }
    let clean_body = req.body.trim();
    if clean_body.is_empty() || clean_body.chars().count() > 4000 || clean_body.contains('\0') {
        return json_err(StatusCode::BAD_REQUEST, "코멘트는 1~4000자여야 합니다");
    }
    let Ok(Some(ver_row)) = state.db.find_review_version(doc.id, ver).await else {
        return json_err(StatusCode::NOT_FOUND, "버전을 찾을 수 없습니다");
    };
    let Ok(Some(page)) = state.db.find_review_page(ver_row.id, num).await else {
        return json_err(StatusCode::NOT_FOUND, "페이지를 찾을 수 없습니다");
    };

    let tags_val = Value::from(clean_tags(req.tags.as_deref().unwrap_or(&[])));
    match state
        .db
        .insert_review_comment(doc.id, page.id, req.parent_id, sess.user.id, clean_body, &tags_val)
        .await
    {
        Ok(Some(comment)) => {
            write_review_audit(
                &state,
                &ctx,
                &sess.user,
                "review.comment.create",
                Some("review_comment"),
                Some(comment.id),
                Some(&doc.title),
                "allow",
                None,
                Some(&json!({ "doc_id": doc.public_id, "page_no": num })),
                "문서 리뷰 페이지 코멘트 작성",
            )
            .await;
            no_store_json(StatusCode::CREATED, json!({ "comment": comment }))
        }
        Ok(None) => json_err(StatusCode::BAD_REQUEST, "상위 댓글을 찾을 수 없습니다"),
        Err(_) => json_err(StatusCode::INTERNAL_SERVER_ERROR, "코멘트 저장 실패"),
    }
}

#[derive(Debug, Deserialize)]
pub struct PatchCommentBody {
    pub body: Option<String>,
    pub resolved: Option<bool>,
}

pub async fn patch_review_comment(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Path(cid): Path<i64>,
    Json(req): Json<PatchCommentBody>,
) -> Response {
    let sess = match require_gated_api_session(&state, &ctx, &headers, "PATCH /review/api/comments/{cid}", true).await {
        Ok(s) => s,
        Err(res) => return res,
    };
    let Ok(Some(target)) = state.db.find_review_comment_target(cid).await else {
        return json_err(StatusCode::NOT_FOUND, "코멘트를 찾을 수 없습니다");
    };
    let synthetic_doc = ReviewDocRow {
        id: target.doc_id,
        public_id: target.doc_public_id,
        title: String::new(),
        description: String::new(),
        visibility: target.visibility.clone(),
        team_id: target.team_id,
        team_name: None,
        source_kind: String::new(),
        source_ref: None,
        current_version: 1,
        created_by: target.doc_created_by,
        owner_username: String::new(),
        owner_display_name: None,
        created_at: chrono::Utc::now(),
        updated_at: chrono::Utc::now(),
        archived_at: target.archived_at,
    };
    if !can_edit_doc(&sess.user, &synthetic_doc) {
        return json_err(StatusCode::FORBIDDEN, "코멘트를 수정할 권한이 없습니다");
    }

    let next_body = match req.body {
        Some(ref b) => {
            if target.author_id != sess.user.id && !can_admin(&sess.user.role) {
                return json_err(StatusCode::FORBIDDEN, "본인이 작성한 코멘트만 고칠 수 있습니다");
            }
            let trimmed = b.trim().to_string();
            if trimmed.is_empty() || trimmed.chars().count() > 4000 || trimmed.contains('\0') {
                return json_err(StatusCode::BAD_REQUEST, "코멘트는 1~4000자여야 합니다");
            }
            Some(trimmed)
        }
        None => None,
    };
    let resolved = req.resolved.map(|r| (r, sess.user.id));

    match state
        .db
        .update_review_comment(cid, next_body.as_deref(), resolved)
        .await
    {
        Ok(Some(comment)) => no_store_json(StatusCode::OK, json!({ "comment": comment })),
        Ok(None) => json_err(StatusCode::NOT_FOUND, "코멘트를 찾을 수 없습니다"),
        Err(_) => json_err(StatusCode::INTERNAL_SERVER_ERROR, "코멘트 수정 실패"),
    }
}

pub async fn delete_review_comment(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Path(cid): Path<i64>,
) -> Response {
    let sess = match require_gated_api_session(&state, &ctx, &headers, "DELETE /review/api/comments/{cid}", true).await {
        Ok(s) => s,
        Err(res) => return res,
    };
    let Ok(Some(target)) = state.db.find_review_comment_target(cid).await else {
        return json_err(StatusCode::NOT_FOUND, "코멘트를 찾을 수 없습니다");
    };
    if target.archived_at.is_some() {
        return json_err(StatusCode::NOT_FOUND, "보관된 문서입니다");
    }
    let synthetic_doc = ReviewDocRow {
        id: target.doc_id,
        public_id: target.doc_public_id,
        title: String::new(),
        description: String::new(),
        visibility: target.visibility.clone(),
        team_id: target.team_id,
        team_name: None,
        source_kind: String::new(),
        source_ref: None,
        current_version: 1,
        created_by: target.doc_created_by,
        owner_username: String::new(),
        owner_display_name: None,
        created_at: chrono::Utc::now(),
        updated_at: chrono::Utc::now(),
        archived_at: target.archived_at,
    };
    if !can_edit_doc(&sess.user, &synthetic_doc) {
        return json_err(StatusCode::FORBIDDEN, "코멘트를 삭제할 권한이 없습니다");
    }
    if target.author_id != sess.user.id
        && target.doc_created_by != sess.user.id
        && !can_admin(&sess.user.role)
    {
        return json_err(StatusCode::FORBIDDEN, "코멘트를 삭제할 권한이 없습니다");
    }
    match state.db.delete_review_comment(cid).await {
        Ok(true) => {
            write_review_audit(
                &state,
                &ctx,
                &sess.user,
                "review.comment.delete",
                Some("review_comment"),
                Some(cid),
                None,
                "allow",
                None,
                Some(&json!({ "doc_id": target.doc_public_id })),
                "문서 리뷰 페이지 코멘트 삭제",
            )
            .await;
            no_store_json(StatusCode::OK, json!({ "deleted": true }))
        }
        _ => json_err(StatusCode::NOT_FOUND, "코멘트를 찾을 수 없습니다"),
    }
}

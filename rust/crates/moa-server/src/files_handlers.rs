use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use axum::body::Body;
use axum::extract::{Extension, Multipart, Path as AxumPath, Query, State};
use axum::http::header::{
    CACHE_CONTROL, CONTENT_DISPOSITION, CONTENT_LENGTH, CONTENT_SECURITY_POLICY, CONTENT_TYPE,
    RETRY_AFTER, X_FRAME_OPTIONS,
};
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use moa_core::authz::{
    can_admin, can_edit_or_delete_item, can_read_item, can_upload_level, folder_fits_under,
    is_valid_access_level, PermissionSpec, LEVEL_PRIVATE, LEVEL_TEAM, ROLE_GUEST,
};
use moa_core::search_text::{
    has_word_char, index_text_file, long_enough, SEARCH_BUSY_MSG, SEARCH_TIMEOUT_MSG,
};
use moa_core::security::{constant_time_eq, sha256_hex};
use moa_core::sensitive::scan_file_sensitive;
use moa_core::storage::{new_stored_name, storage_path_for, tmp_dir_for};
use moa_core::upload::{
    preview_kind_for_ext, sanitize_original_name, verify_magic_and_mime, BLOCKED_EXT,
    MAX_DAILY_QUOTA_BYTES, MAX_UPLOAD_BYTES, SAMPLE_WINDOW_BYTES,
};
use moa_db::audit::AuditInput;
use moa_db::files::{InsertFileInput, SearchFilesOutcome, ShareConsumeOutcome};
use moa_db::models::{FileListItem, FolderRow, UserRow};
use rand::rngs::OsRng;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_util::io::ReaderStream;
use uuid::Uuid;

use crate::middleware::{require_gated_api_session, RequestContext};
use crate::router::AppState;
use crate::token_handlers::{has_api_token_header, require_api_token};

#[derive(Serialize)]
struct ErrorBody<'a> {
    error: &'a str,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FolderCreateRequest {
    pub parent_id: Option<i64>,
    pub name: String,
    pub access_level: String,
    pub team_id: Option<i64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FolderUpdateRequest {
    pub name: Option<String>,
    pub access_level: Option<String>,
    pub team_id: Option<i64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileUpdateRequest {
    pub original_name: Option<String>,
    pub description: Option<String>,
    pub access_level: Option<String>,
    pub team_id: Option<i64>,
    pub folder_id: Option<Option<i64>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShareCreateRequest {
    pub expires_hours: i32,
    pub max_downloads: i32,
    pub reason_text: Option<String>,
}

struct TempFileGuard(Option<PathBuf>);

impl TempFileGuard {
    fn disarm(mut self) -> PathBuf {
        self.0.take().expect("temp file already taken")
    }
}

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        if let Some(path) = self.0.take() {
            let _ = std::fs::remove_file(path);
        }
    }
}

fn json_err(status: StatusCode, msg: &'static str) -> Response {
    (status, Json(ErrorBody { error: msg })).into_response()
}

pub(crate) async fn load_user_perms(
    state: &AppState,
    role: &str,
) -> Result<Vec<PermissionSpec>, ()> {
    let rows = state.db.list_permissions(role).await.map_err(|_| ())?;
    Ok(rows
        .into_iter()
        .map(|p| PermissionSpec {
            access_level: p.access_level,
            can_read: p.can_read,
            can_upload: p.can_upload,
        })
        .collect())
}

pub(crate) async fn can_read_file_effective(
    state: &AppState,
    user: &UserRow,
    perms: &[PermissionSpec],
    f: &FileListItem,
) -> (bool, &'static str) {
    if f.access_level == LEVEL_PRIVATE {
        match state.db.private_reach(user.id, "file", f.id).await.ok().flatten().as_deref() {
            Some("owner") => (true, "owner"),
            Some("write" | "view") => (true, "grant"),
            _ if can_admin(&user.role) => (true, "admin_override"),
            _ => (false, "role_not_permitted"),
        }
    } else if can_read_item(
        &user.role,
        user.id,
        user.team_id,
        perms,
        &f.access_level,
        f.team_id,
        f.uploaded_by,
    ) {
        (true, "role")
    } else {
        (false, "role_not_permitted")
    }
}

pub(crate) async fn can_read_folder_effective(
    state: &AppState,
    user: &UserRow,
    perms: &[PermissionSpec],
    fo: &FolderRow,
) -> bool {
    state
        .db
        .can_read_folder_effective(user.id, &user.role, user.team_id, perms, fo)
        .await
}

pub(crate) async fn can_folder_put_effective(
    state: &AppState,
    user: &UserRow,
    perms: &[PermissionSpec],
    fo: &FolderRow,
) -> bool {
    if fo.access_level == LEVEL_PRIVATE {
        matches!(
            state.db.private_reach(user.id, "folder", fo.id).await.ok().flatten().as_deref(),
            Some("owner" | "write")
        )
    } else {
        can_read_folder_effective(state, user, perms, fo).await
    }
}

pub(crate) async fn can_edit_file_effective(
    state: &AppState,
    user: &UserRow,
    f: &FileListItem,
) -> bool {
    if f.access_level == LEVEL_PRIVATE {
        matches!(
            state.db.private_reach(user.id, "file", f.id).await.ok().flatten().as_deref(),
            Some("owner" | "write")
        )
    } else {
        can_edit_or_delete_item(
            &user.role,
            user.id,
            user.team_id,
            &f.access_level,
            f.team_id,
            f.uploaded_by,
        )
    }
}

pub(crate) fn is_zip_exec_archive(path: &Path) -> bool {
    let Ok(file) = std::fs::File::open(path) else {
        return false;
    };
    let Ok(mut zip) = zip::ZipArchive::new(file) else {
        return false;
    };
    for idx in 0..zip.len().min(2000) {
        let Ok(entry) = zip.by_index(idx) else {
            continue;
        };
        if entry.is_dir() {
            continue;
        }
        let name = entry.name();
        if let Some(ext) = name.rsplit(['/', '\\']).next().and_then(|base| base.rsplit('.').next()) {
            let low = ext.to_ascii_lowercase();
            if BLOCKED_EXT.contains(&low.as_str()) || low == "jar" || low == "zip" {
                return true;
            }
        }
    }
    false
}

fn can_read_folder_row(
    sess_user: &UserRow,
    perms: &[PermissionSpec],
    fo: &FolderRow,
) -> bool {
    can_read_item(
        &sess_user.role,
        sess_user.id,
        sess_user.team_id,
        perms,
        &fo.access_level,
        fo.team_id,
        fo.created_by,
    )
}

fn validate_folder_name(raw: &str) -> Result<String, &'static str> {
    let trimmed = raw.trim();
    let len = trimmed.chars().count();
    if !(1..=50).contains(&len)
        || trimmed.chars().any(char::is_control)
        || trimmed.contains('/')
        || trimmed.contains('\\')
    {
        return Err("폴더 이름은 1~50자 이내여야 하며 /, \\ 및 제어문자를 쓸 수 없습니다");
    }
    Ok(trimmed.to_string())
}

async fn validate_level_and_team(
    state: &AppState,
    user: &moa_db::models::UserRow,
    perms: &[PermissionSpec],
    access_level: &str,
    team_id: Option<i64>,
) -> Result<Option<i64>, (StatusCode, &'static str)> {
    if !is_valid_access_level(access_level) {
        return Err((StatusCode::BAD_REQUEST, "접근 등급이 올바르지 않습니다"));
    }
    let normalized_team = if access_level == LEVEL_TEAM {
        team_id
    } else {
        if team_id.is_some() {
            return Err((StatusCode::BAD_REQUEST, "팀 지정은 'team' 등급에서만 사용할 수 있습니다"));
        }
        None
    };
    if !can_upload_level(
        &user.role,
        user.team_id,
        perms,
        access_level,
        normalized_team,
    ) {
        return Err((StatusCode::FORBIDDEN, "해당 등급으로 저장할 권한이 없습니다"));
    }
    if let Some(tid) = normalized_team {
        match state.db.team_exists_active(tid).await {
            Ok(true) => {}
            Ok(false) => return Err((StatusCode::BAD_REQUEST, "유효한 팀이 아닙니다")),
            Err(_) => return Err((StatusCode::INTERNAL_SERVER_ERROR, "서버 오류")),
        }
    }
    Ok(normalized_team)
}

pub(crate) fn serialize_file_item(
    f: &FileListItem,
    user: &UserRow,
) -> serde_json::Value {
    let can_edit = can_edit_or_delete_item(
        &user.role,
        user.id,
        user.team_id,
        &f.access_level,
        f.team_id,
        f.uploaded_by,
    );
    let uploader_label = match f.uploader_display_name.as_deref().map(str::trim) {
        Some(n) if !n.is_empty() => format!("{n} ({})", f.uploader_username),
        _ => f.uploader_username.clone(),
    };
    json!({
        "id": f.public_id,
        "public_id": f.public_id,
        "name": f.original_name,
        "original_name": f.original_name,
        "ext": f.ext,
        "mime": f.mime,
        "size_bytes": f.size_bytes,
        "description": f.description,
        "access_level": f.access_level,
        "team_id": f.team_id,
        "team_name": f.team_name,
        "folder_id": f.folder_id,
        "folder_name": f.folder_name,
        "uploaded_by": f.uploader_username,
        "uploader_name": uploader_label,
        "created_at": f.created_at,
        "deleted_at": f.deleted_at,
        "sensitive": !f.sensitive_flags.is_empty(),
        "scan_status": f.scan_status,
        "exec_content": f.exec_content,
        "preview_kind": if f.exec_content || f.scan_status != "clean" {
            "none"
        } else {
            preview_kind_for_ext(&f.ext)
        },
        "can_edit": can_edit,
        "can_delete": can_edit,
        "can_share": can_edit && !f.exec_content && f.scan_status == "clean",
    })
}

pub(crate) async fn verify_file_sha256(path: &Path, expected_hex: &str) -> Result<bool, ()> {
    let mut file = tokio::fs::File::open(path).await.map_err(|_| ())?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 65_536];
    loop {
        let n = file.read(&mut buf).await.map_err(|_| ())?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let computed = hex::encode(hasher.finalize());
    Ok(constant_time_eq(&computed, &expected_hex.to_ascii_lowercase()))
}

fn percent_encode_utf8(input: &str) -> String {
    let mut out = String::with_capacity(input.len() * 2);
    for b in input.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(*b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

pub(crate) fn build_content_disposition_attachment(original_name: &str) -> String {
    let ascii_fallback: String = original_name
        .chars()
        .map(|c| {
            if c.is_ascii_graphic() && !matches!(c, '"' | '\\' | ';') {
                c
            } else if c == ' ' {
                '_'
            } else {
                '_'
            }
        })
        .take(120)
        .collect();
    let encoded = percent_encode_utf8(original_name);
    format!(
        "attachment; filename=\"{ascii_fallback}\"; filename*=UTF-8''{encoded}"
    )
}

pub(crate) async fn stream_stored_file_response(
    path: &Path,
    mime: &str,
    size_bytes: i64,
    disposition: String,
    inline_sandbox: bool,
) -> Result<Response, StatusCode> {
    let file = tokio::fs::File::open(path)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let stream = ReaderStream::new(file);
    let body = Body::from_stream(stream);

    let mut res = Response::new(body);
    *res.status_mut() = StatusCode::OK;
    let headers = res.headers_mut();
    headers.insert(
        CONTENT_TYPE,
        HeaderValue::from_str(mime).unwrap_or_else(|_| HeaderValue::from_static("application/octet-stream")),
    );
    headers.insert(
        CONTENT_LENGTH,
        HeaderValue::from_str(&size_bytes.to_string()).unwrap_or_else(|_| HeaderValue::from_static("0")),
    );
    if let Ok(val) = HeaderValue::from_str(&disposition) {
        headers.insert(CONTENT_DISPOSITION, val);
    }
    headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));

    if inline_sandbox {
        headers.insert(
            CONTENT_SECURITY_POLICY,
            HeaderValue::from_static(
                "default-src 'none'; img-src 'self'; media-src 'self'; object-src 'self'; style-src 'none'; script-src 'none'; frame-ancestors 'self'",
            ),
        );
        headers.insert(X_FRAME_OPTIONS, HeaderValue::from_static("SAMEORIGIN"));
    }

    Ok(res)
}

pub async fn get_teams(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    if let Err(res) =
        require_gated_api_session(&state, &ctx, &headers, "GET /api/teams", false).await
    {
        return res;
    }
    let Ok(teams) = state.db.list_active_teams().await else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    };
    (StatusCode::OK, Json(json!({ "teams": teams }))).into_response()
}

pub async fn get_folders(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let sess = match require_gated_api_session(&state, &ctx, &headers, "GET /api/folders", false).await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    let Ok(perms) = load_user_perms(&state, &sess.user.role).await else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    };
    let Ok(all) = state.db.list_folders().await else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    };
    let priv_ids: HashSet<i64> = state
        .db
        .visible_private_folder_ids(sess.user.id)
        .await
        .unwrap_or_default()
        .into_iter()
        .collect();

    let visible: Vec<serde_json::Value> = all
        .into_iter()
        .filter(|fo| {
            if fo.access_level == LEVEL_PRIVATE {
                priv_ids.contains(&fo.id)
            } else {
                can_read_folder_row(&sess.user, &perms, fo)
            }
        })
        .map(|fo| {
            let can_edit = can_edit_or_delete_item(
                &sess.user.role,
                sess.user.id,
                sess.user.team_id,
                &fo.access_level,
                fo.team_id,
                fo.created_by,
            );
            json!({
                "id": fo.id,
                "parent_id": fo.parent_id,
                "name": fo.name,
                "depth": fo.depth,
                "access_level": fo.access_level,
                "team_id": fo.team_id,
                "team_name": fo.team_name,
                "created_by": fo.created_by,
                "can_edit": can_edit,
                "can_delete": can_edit,
            })
        })
        .collect();

    (StatusCode::OK, Json(json!({ "folders": visible }))).into_response()
}

pub async fn post_folder(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Json(payload): Json<FolderCreateRequest>,
) -> Response {
    let sess =
        match require_gated_api_session(&state, &ctx, &headers, "POST /api/folders", true).await {
            Ok(s) => s,
            Err(res) => return res,
        };
    let name = match validate_folder_name(&payload.name) {
        Ok(n) => n,
        Err(msg) => return json_err(StatusCode::BAD_REQUEST, msg),
    };
    let Ok(perms) = load_user_perms(&state, &sess.user.role).await else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    };
    let team_id = match validate_level_and_team(
        &state,
        &sess.user,
        &perms,
        &payload.access_level,
        payload.team_id,
    )
    .await
    {
        Ok(tid) => tid,
        Err((st, msg)) => return json_err(st, msg),
    };

    let mut depth = 1;
    if let Some(pid) = payload.parent_id {
        let Ok(Some(parent)) = state.db.find_folder(pid).await else {
            return json_err(StatusCode::NOT_FOUND, "상위 폴더를 찾을 수 없습니다");
        };
        if !can_folder_put_effective(&state, &sess.user, &perms, &parent).await
            || (!can_edit_or_delete_item(
                &sess.user.role,
                sess.user.id,
                sess.user.team_id,
                &parent.access_level,
                parent.team_id,
                parent.created_by,
            ) && parent.access_level != LEVEL_PRIVATE)
        {
            return json_err(StatusCode::FORBIDDEN, "상위 폴더에 하위 폴더를 만들 권한이 없습니다");
        }
        if parent.depth >= 5 {
            return json_err(StatusCode::BAD_REQUEST, "폴더 깊이는 최대 5단계까지 가능합니다");
        }
        if !folder_fits_under(&parent.access_level, parent.team_id, &payload.access_level, team_id) {
            return json_err(
                StatusCode::BAD_REQUEST,
                "하위 폴더 등급은 상위 폴더보다 넓을 수 없습니다",
            );
        }
        depth = parent.depth + 1;
    }

    let created_id = match state
        .db
        .create_folder(
            payload.parent_id,
            &name,
            depth,
            &payload.access_level,
            team_id,
            sess.user.id,
        )
        .await
    {
        Ok(id) => id,
        Err(_) => return json_err(StatusCode::BAD_REQUEST, "같은 위치에 같은 이름의 폴더가 있거나 만들 수 없습니다"),
    };

    let _ = state
        .db
        .insert_audit_log(
            &AuditInput {
                request_id: ctx.request_id,
                actor_id: Some(sess.user.id),
                actor_name: Some(&sess.user.username),
                actor_role: Some(&sess.user.role),
                action: "folder.create",
                target_type: Some("folder"),
                target_id: Some(created_id),
                target_name: Some(&name),
                access_level: Some(&payload.access_level),
                result: "allow",
                reason: None,
                ip: ctx.client_ip.as_deref(),
                user_agent: ctx.user_agent.as_deref(),
                detail: Some(&json!({ "parent_id": payload.parent_id, "depth": depth })),
                summary: "폴더 생성",
            },
            &state.config.audit_log_file,
        )
        .await;

    (StatusCode::CREATED, Json(json!({ "ok": true, "id": created_id }))).into_response()
}

pub async fn patch_folder(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(folder_id): AxumPath<i64>,
    Json(payload): Json<FolderUpdateRequest>,
) -> Response {
    let sess = match require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "PATCH /api/folders/{num}",
        true,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    let Ok(perms) = load_user_perms(&state, &sess.user.role).await else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    };
    let Ok(Some(folder)) = state.db.find_folder(folder_id).await else {
        return json_err(StatusCode::NOT_FOUND, "찾을 수 없습니다");
    };
    let can_edit_folder = if folder.access_level == LEVEL_PRIVATE {
        can_folder_put_effective(&state, &sess.user, &perms, &folder).await
            || can_edit_or_delete_item(
                &sess.user.role,
                sess.user.id,
                sess.user.team_id,
                &folder.access_level,
                folder.team_id,
                folder.created_by,
            )
    } else {
        can_read_folder_row(&sess.user, &perms, &folder)
            && can_edit_or_delete_item(
                &sess.user.role,
                sess.user.id,
                sess.user.team_id,
                &folder.access_level,
                folder.team_id,
                folder.created_by,
            )
    };
    if !can_edit_folder {
        return json_err(StatusCode::FORBIDDEN, "권한이 없습니다");
    }
    if moa_core::authz::requires_reauth("file.delete", "DELETE /api/folders/{num}", &sess.origin)
        && !sess.reauth_fresh
    {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({
                "error": "관리 기능을 쓰려면 비밀번호를 다시 확인해야 합니다",
                "next": "reauth",
            })),
        )
            .into_response();
    }

    let next_name = match payload.name.as_deref() {
        Some(n) => match validate_folder_name(n) {
            Ok(v) => v,
            Err(msg) => return json_err(StatusCode::BAD_REQUEST, msg),
        },
        None => folder.name.clone(),
    };
    let next_level = payload
        .access_level
        .as_deref()
        .unwrap_or(&folder.access_level);
    let next_team = if payload.access_level.is_some() || payload.team_id.is_some() {
        payload.team_id
    } else {
        folder.team_id
    };

    let validated_team =
        match validate_level_and_team(&state, &sess.user, &perms, next_level, next_team).await {
            Ok(tid) => tid,
            Err((st, msg)) => return json_err(st, msg),
        };

    if let Some(pid) = folder.parent_id {
        if let Ok(Some(parent)) = state.db.find_folder(pid).await {
            if !folder_fits_under(&parent.access_level, parent.team_id, next_level, validated_team)
            {
                return json_err(
                    StatusCode::BAD_REQUEST,
                    "하위 폴더 등급은 상위 폴더보다 넓을 수 없습니다",
                );
            }
        }
    }

    if state
        .db
        .update_folder(folder_id, &next_name, next_level, validated_team)
        .await
        .is_err()
    {
        return json_err(StatusCode::BAD_REQUEST, "폴더를 수정할 수 없습니다");
    }

    let _ = state
        .db
        .insert_audit_log(
            &AuditInput {
                request_id: ctx.request_id,
                actor_id: Some(sess.user.id),
                actor_name: Some(&sess.user.username),
                actor_role: Some(&sess.user.role),
                action: "folder.update",
                target_type: Some("folder"),
                target_id: Some(folder_id),
                target_name: Some(&next_name),
                access_level: Some(next_level),
                result: "allow",
                reason: None,
                ip: ctx.client_ip.as_deref(),
                user_agent: ctx.user_agent.as_deref(),
                detail: None,
                summary: "폴더 정보 수정",
            },
            &state.config.audit_log_file,
        )
        .await;

    (StatusCode::OK, Json(json!({ "ok": true }))).into_response()
}

pub async fn delete_folder(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(folder_id): AxumPath<i64>,
) -> Response {
    let sess = match require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "DELETE /api/folders/{num}",
        true,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    let Ok(perms) = load_user_perms(&state, &sess.user.role).await else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    };
    let Ok(Some(folder)) = state.db.find_folder(folder_id).await else {
        return json_err(StatusCode::NOT_FOUND, "찾을 수 없습니다");
    };
    let can_edit_folder = if folder.access_level == LEVEL_PRIVATE {
        can_folder_put_effective(&state, &sess.user, &perms, &folder).await
            || can_edit_or_delete_item(
                &sess.user.role,
                sess.user.id,
                sess.user.team_id,
                &folder.access_level,
                folder.team_id,
                folder.created_by,
            )
    } else {
        can_read_folder_row(&sess.user, &perms, &folder)
            && can_edit_or_delete_item(
                &sess.user.role,
                sess.user.id,
                sess.user.team_id,
                &folder.access_level,
                folder.team_id,
                folder.created_by,
            )
    };
    if !can_edit_folder {
        return json_err(StatusCode::FORBIDDEN, "권한이 없습니다");
    }
    if moa_core::authz::requires_reauth("file.delete", "DELETE /api/folders/{num}", &sess.origin)
        && !sess.reauth_fresh
    {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({
                "error": "관리 기능을 쓰려면 비밀번호를 다시 확인해야 합니다",
                "next": "reauth",
            })),
        )
            .into_response();
    }

    match state.db.folder_has_children_or_files(folder_id).await {
        Ok(true) => {
            return json_err(
                StatusCode::BAD_REQUEST,
                "안에 파일이나 하위 폴더가 있어 지울 수 없습니다",
            );
        }
        Ok(false) => {}
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    }

    if !matches!(state.db.delete_folder(folder_id).await, Ok(true)) {
        return json_err(StatusCode::BAD_REQUEST, "폴더를 삭제할 수 없습니다");
    }

    let _ = state
        .db
        .insert_audit_log(
            &AuditInput {
                request_id: ctx.request_id,
                actor_id: Some(sess.user.id),
                actor_name: Some(&sess.user.username),
                actor_role: Some(&sess.user.role),
                action: "folder.delete",
                target_type: Some("folder"),
                target_id: Some(folder_id),
                target_name: Some(&folder.name),
                access_level: Some(&folder.access_level),
                result: "allow",
                reason: None,
                ip: ctx.client_ip.as_deref(),
                user_agent: ctx.user_agent.as_deref(),
                detail: None,
                summary: "빈 폴더 삭제",
            },
            &state.config.audit_log_file,
        )
        .await;

    (StatusCode::OK, Json(json!({ "ok": true }))).into_response()
}

pub async fn get_files(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let via_token = has_api_token_header(&headers);
    let user = if via_token {
        match require_api_token(&state, &ctx, &headers, "GET /api/files", Some("read")).await {
            Ok(tok) => tok.user,
            Err(res) => return res,
        }
    } else {
        match require_gated_api_session(&state, &ctx, &headers, "GET /api/files", false).await {
            Ok(s) => s.user,
            Err(res) => return res,
        }
    };
    let Ok(perms) = load_user_perms(&state, &user.role).await else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    };

    let raw_folder = q
        .get("folder")
        .or_else(|| q.get("folder_id"))
        .map(|s| s.trim())
        .filter(|s| !s.is_empty());
    let search_q_trimmed = q.get("q").map(|s| s.trim()).filter(|s| !s.is_empty());

    let folder_filter: Option<Option<i64>> = match raw_folder {
        Some(raw) => {
            let Ok(fid) = raw.parse::<i64>() else {
                return json_err(StatusCode::NOT_FOUND, "폴더를 찾을 수 없습니다");
            };
            if fid < 0 {
                return json_err(StatusCode::NOT_FOUND, "폴더를 찾을 수 없습니다");
            }
            if fid == 0 {
                Some(None)
            } else {
                match state.db.find_folder(fid).await {
                    Ok(Some(fo)) if can_read_folder_effective(&state, &user, &perms, &fo).await => Some(Some(fid)),
                    Ok(Some(_)) => return json_err(StatusCode::FORBIDDEN, "폴더를 볼 권한이 없습니다"),
                    Ok(None) => return json_err(StatusCode::NOT_FOUND, "폴더를 찾을 수 없습니다"),
                    Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
                }
            }
        }
        None => {
            if search_q_trimmed.is_some() {
                // Global search across all visible folders when ?q=... is set without folder
                None
            } else {
                Some(None)
            }
        }
    };

    let global_search = folder_filter.is_none();
    let sort_by = q.get("sort").map(String::as_str).unwrap_or("created_at");
    let sort_dir = q.get("dir").map(String::as_str).unwrap_or("desc");
    let page = q
        .get("page")
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(1)
        .max(1);
    let per_page = q
        .get("per_page")
        .or_else(|| q.get("limit"))
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(50)
        .clamp(1, 100);

    if let Some(sq) = search_q_trimmed {
        if global_search && !long_enough(sq) {
            if via_token {
                let mut res = (StatusCode::OK, Json(json!([]))).into_response();
                res.headers_mut().insert(
                    HeaderName::from_static("x-search-status"),
                    HeaderValue::from_static("short"),
                );
                return res;
            }
            let mut res = (
                StatusCode::OK,
                Json(json!({
                    "items": [],
                    "files": [],
                    "total": 0,
                    "total_capped": false,
                    "page": page,
                    "per_page": per_page,
                    "scope": "all",
                })),
            )
                .into_response();
            res.headers_mut().insert(
                HeaderName::from_static("x-search-status"),
                HeaderValue::from_static("short"),
            );
            return res;
        }
        if !has_word_char(sq) {
            if via_token {
                return (StatusCode::OK, Json(json!([]))).into_response();
            }
            return (
                StatusCode::OK,
                Json(json!({
                    "items": [],
                    "files": [],
                    "total": 0,
                    "total_capped": false,
                    "page": page,
                    "per_page": per_page,
                    "scope": if global_search { "all" } else { "folder" },
                })),
            )
                .into_response();
        }
    }

    let rows = if let Some(sq) = search_q_trimmed {
        match state
            .db
            .search_active_files_guarded(user.id, sq, folder_filter, sort_by, sort_dir)
            .await
        {
            Ok(SearchFilesOutcome::Rows(r)) => r,
            Ok(SearchFilesOutcome::Busy) => {
                let mut res = (
                    StatusCode::TOO_MANY_REQUESTS,
                    Json(json!({
                        "error": SEARCH_BUSY_MSG,
                        "search_status": "busy",
                        "notice": SEARCH_BUSY_MSG,
                        "items": [],
                        "files": [],
                        "total": 0,
                    })),
                )
                    .into_response();
                res.headers_mut().insert(RETRY_AFTER, HeaderValue::from_static("1"));
                return res;
            }
            Ok(SearchFilesOutcome::Timeout) => {
                if via_token {
                    let mut res = (StatusCode::OK, Json(json!([]))).into_response();
                    res.headers_mut().insert(
                        HeaderName::from_static("x-search-status"),
                        HeaderValue::from_static("timeout"),
                    );
                    return res;
                }
                return (
                    StatusCode::OK,
                    Json(json!({
                        "items": [],
                        "files": [],
                        "total": 0,
                        "total_capped": false,
                        "page": page,
                        "per_page": per_page,
                        "scope": if global_search { "all" } else { "folder" },
                        "search_status": "timeout",
                        "notice": SEARCH_TIMEOUT_MSG,
                    })),
                )
                    .into_response();
            }
            Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
        }
    } else {
        match state
            .db
            .list_active_files(folder_filter, None, sort_by, sort_dir)
            .await
        {
            Ok(r) => r,
            Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
        }
    };

    let priv_file_ids: HashSet<i64> = state
        .db
        .visible_private_file_ids(user.id)
        .await
        .unwrap_or_default()
        .into_iter()
        .collect();

    let visible: Vec<FileListItem> = rows
        .into_iter()
        .filter(|f| {
            if f.access_level == LEVEL_PRIVATE {
                priv_file_ids.contains(&f.id)
            } else {
                can_read_item(
                    &user.role,
                    user.id,
                    user.team_id,
                    &perms,
                    &f.access_level,
                    f.team_id,
                    f.uploaded_by,
                )
            }
        })
        .collect();
    let total = visible.len();
    let start = (page - 1).saturating_mul(per_page).min(total);
    let end = (start + per_page).min(total);

    if via_token {
        let token_items: Vec<serde_json::Value> = visible[start..end]
            .iter()
            .map(|f| {
                json!({
                    "id": f.public_id,
                    "name": f.original_name,
                    "level": f.access_level,
                    "size": f.size_bytes,
                    "uploaded_at": f.created_at,
                    "exec_content": f.exec_content,
                })
            })
            .collect();
        return (StatusCode::OK, Json(token_items)).into_response();
    }

    let items: Vec<serde_json::Value> = visible[start..end]
        .iter()
        .map(|f| serialize_file_item(f, &user))
        .collect();

    (
        StatusCode::OK,
        Json(json!({
            "items": items,
            "files": items,
            "total": total,
            "total_capped": false,
            "page": page,
            "per_page": per_page,
            "scope": if global_search { "all" } else { "folder" },
        })),
    )
        .into_response()
}

pub async fn post_upload_file(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    multipart: Multipart,
) -> Response {
    let sess =
        match require_gated_api_session(&state, &ctx, &headers, "POST /api/files", true).await {
            Ok(s) => s,
            Err(res) => return res,
        };
    run_upload_core(
        state,
        ctx,
        sess.user,
        sess.acting,
        multipart,
        "access_level",
        "internal",
        false,
    )
    .await
}

pub async fn post_api_upload(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    multipart: Multipart,
) -> Response {
    let tok = match crate::token_handlers::require_api_token(
        &state,
        &ctx,
        &headers,
        "POST /api/upload",
        Some("upload"),
    )
    .await
    {
        Ok(t) => t,
        Err(res) => return res,
    };
    if tok.user.role == ROLE_GUEST {
        return json_err(StatusCode::FORBIDDEN, "권한이 없습니다");
    }
    run_upload_core(state, ctx, tok.user, false, multipart, "level", "public", true).await
}

async fn run_upload_core(
    state: AppState,
    ctx: RequestContext,
    user: UserRow,
    acting: bool,
    mut multipart: Multipart,
    level_field: &str,
    default_level: &str,
    api_token_mode: bool,
) -> Response {
    let Ok(perms) = load_user_perms(&state, &user.role).await else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    };

    let tmp_dir = tmp_dir_for(&state.config.storage_dir);
    if tokio::fs::create_dir_all(&tmp_dir).await.is_err() {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "임시 저장소를 준비할 수 없습니다");
    }

    let mut raw_name: Option<String> = None;
    let mut access_level = default_level.to_string();
    let mut team_id_raw: Option<i64> = None;
    let mut folder_id: Option<i64> = None;
    let mut description = String::new();
    let mut temp_guard: Option<TempFileGuard> = None;
    let mut total_bytes: u64 = 0;
    let mut sha256_hex_str: Option<String> = None;
    let mut head_sample: Vec<u8> = Vec::with_capacity(SAMPLE_WINDOW_BYTES);
    let mut tail_sample: Vec<u8> = Vec::new();

    while let Ok(Some(mut field)) = multipart.next_field().await {
        let field_name = field.name().unwrap_or("").to_string();
        if field_name == "file" {
            if temp_guard.is_some() {
                return json_err(StatusCode::BAD_REQUEST, "한 번에 하나의 파일만 업로드할 수 있습니다");
            }
            raw_name = field.file_name().map(str::to_string);

            let part_path = tmp_dir.join(format!("{}.part", Uuid::new_v4()));
            let Ok(mut tmp_file) = tokio::fs::File::create(&part_path).await else {
                return json_err(StatusCode::INTERNAL_SERVER_ERROR, "임시 파일을 열 수 없습니다");
            };
            temp_guard = Some(TempFileGuard(Some(part_path)));

            let mut hasher = Sha256::new();
            loop {
                match field.chunk().await {
                    Ok(Some(chunk)) => {
                        let next_len = total_bytes.saturating_add(chunk.len() as u64);
                        if next_len > MAX_UPLOAD_BYTES {
                            return json_err(
                                StatusCode::PAYLOAD_TOO_LARGE,
                                "파일 크기는 100MB를 넘을 수 없습니다",
                            );
                        }
                        if head_sample.len() < SAMPLE_WINDOW_BYTES {
                            let need = (SAMPLE_WINDOW_BYTES - head_sample.len()).min(chunk.len());
                            head_sample.extend_from_slice(&chunk[..need]);
                        }
                        if chunk.len() >= SAMPLE_WINDOW_BYTES {
                            tail_sample.clear();
                            tail_sample.extend_from_slice(
                                &chunk[chunk.len() - SAMPLE_WINDOW_BYTES..],
                            );
                        } else {
                            tail_sample.extend_from_slice(&chunk);
                            if tail_sample.len() > SAMPLE_WINDOW_BYTES {
                                let drain_n = tail_sample.len() - SAMPLE_WINDOW_BYTES;
                                tail_sample.drain(..drain_n);
                            }
                        }

                        if tmp_file.write_all(&chunk).await.is_err() {
                            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "파일 저장 실패");
                        }
                        hasher.update(&chunk);
                        total_bytes = next_len;
                    }
                    Ok(None) => break,
                    Err(_) => {
                        return json_err(StatusCode::BAD_REQUEST, "업로드 데이터를 읽을 수 없습니다");
                    }
                }
            }
            if tmp_file.flush().await.is_err() {
                return json_err(StatusCode::INTERNAL_SERVER_ERROR, "파일 저장 실패");
            }
            sha256_hex_str = Some(hex::encode(hasher.finalize()));
        } else if let Ok(val) = field.text().await {
            if field_name == level_field {
                let trimmed = val.trim();
                access_level = if trimmed.is_empty() {
                    default_level.to_string()
                } else {
                    trimmed.to_string()
                };
            } else {
                match field_name.as_str() {
                    "team_id" => {
                        let t = val.trim();
                        if !t.is_empty() {
                            team_id_raw = t.parse::<i64>().ok();
                        }
                    }
                    "folder_id" => {
                        let f = val.trim();
                        if !f.is_empty() {
                            folder_id = f.parse::<i64>().ok();
                        }
                    }
                    "description" => description = val.trim().to_string(),
                    _ => {}
                }
            }
        }
    }

    let Some(guard) = temp_guard else {
        return json_err(StatusCode::BAD_REQUEST, "업로드할 파일을 선택해 주세요");
    };
    if total_bytes == 0 {
        return json_err(StatusCode::BAD_REQUEST, "빈 파일은 업로드할 수 없습니다");
    }
    if description.chars().count() > 500 || description.chars().any(|c| c.is_control() && c != '\n' && c != '\r' && c != '\t') {
        return json_err(StatusCode::BAD_REQUEST, "설명은 500자 이하의 일반 텍스트여야 합니다");
    }

    let team_id =
        match validate_level_and_team(&state, &user, &perms, &access_level, team_id_raw).await
        {
            Ok(tid) => tid,
            Err((st, msg)) => {
                if api_token_mode && st == StatusCode::FORBIDDEN {
                    return json_err(
                        StatusCode::FORBIDDEN,
                        "이 계정은 그 등급(팀)으로 올릴 권한이 없습니다",
                    );
                }
                return json_err(st, msg);
            }
        };

    if let Some(fid) = folder_id {
        let Ok(Some(folder)) = state.db.find_folder(fid).await else {
            return json_err(StatusCode::NOT_FOUND, "대상 폴더를 찾을 수 없습니다");
        };
        if !can_folder_put_effective(&state, &user, &perms, &folder).await
            || (folder.access_level != LEVEL_PRIVATE
                && !can_edit_or_delete_item(
                    &user.role,
                    user.id,
                    user.team_id,
                    &folder.access_level,
                    folder.team_id,
                    folder.created_by,
                ))
        {
            return json_err(StatusCode::FORBIDDEN, "이 폴더에 업로드할 권한이 없습니다");
        }
        if !folder_fits_under(&folder.access_level, folder.team_id, &access_level, team_id) {
            return json_err(
                StatusCode::BAD_REQUEST,
                "파일 등급은 폴더 등급보다 넓을 수 없습니다",
            );
        }
    }

    let daily_used = state
        .db
        .user_daily_upload_bytes(user.id)
        .await
        .unwrap_or(0);
    if daily_used.saturating_add(total_bytes as i64) > MAX_DAILY_QUOTA_BYTES {
        return json_err(
            if api_token_mode {
                StatusCode::PAYLOAD_TOO_LARGE
            } else {
                StatusCode::BAD_REQUEST
            },
            "오늘 업로드 가능한 2GB 한도를 초과했습니다",
        );
    }

    let (clean_name, ext) = match sanitize_original_name(raw_name.as_deref().unwrap_or("")) {
        Ok(pair) => pair,
        Err(err) => {
            let _ = state
                .db
                .insert_audit_log(
                    &AuditInput {
                        request_id: ctx.request_id,
                        actor_id: Some(user.id),
                        actor_name: Some(&user.username),
                        actor_role: Some(&user.role),
                        action: "file.upload",
                        target_type: Some("file"),
                        target_id: None,
                        target_name: raw_name.as_deref(),
                        access_level: Some(&access_level),
                        result: "deny",
                        reason: Some("bad_filename"),
                        ip: ctx.client_ip.as_deref(),
                        user_agent: ctx.user_agent.as_deref(),
                        detail: None,
                        summary: "파일 업로드 거부 (이름/확장자)",
                    },
                    &state.config.audit_log_file,
                )
                .await;
            return (StatusCode::BAD_REQUEST, Json(ErrorBody { error: err.public_message() })).into_response();
        }
    };

    let verified_mime = match verify_magic_and_mime(&ext, &head_sample, &tail_sample) {
        Ok(m) => m,
        Err(err) => {
            let _ = state
                .db
                .insert_audit_log(
                    &AuditInput {
                        request_id: ctx.request_id,
                        actor_id: Some(user.id),
                        actor_name: Some(&user.username),
                        actor_role: Some(&user.role),
                        action: "file.upload",
                        target_type: Some("file"),
                        target_id: None,
                        target_name: Some(&clean_name),
                        access_level: Some(&access_level),
                        result: "deny",
                        reason: Some("mime_mismatch"),
                        ip: ctx.client_ip.as_deref(),
                        user_agent: ctx.user_agent.as_deref(),
                        detail: None,
                        summary: "파일 업로드 거부 (내용/MIME 불일치)",
                    },
                    &state.config.audit_log_file,
                )
                .await;
            return (StatusCode::BAD_REQUEST, Json(ErrorBody { error: err.public_message() })).into_response();
        }
    };

    let stored_name = match new_stored_name(&ext) {
        Ok(s) => s,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };
    if tokio::fs::create_dir_all(&state.config.storage_dir)
        .await
        .is_err()
    {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "저장소 폴더를 열 수 없습니다");
    }
    let Ok(dest_path) = storage_path_for(&state.config.storage_dir, &stored_name) else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "저장 경로 오류");
    };
    if let Some(parent) = dest_path.parent() {
        if tokio::fs::create_dir_all(parent).await.is_err() {
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "하위 폴더 생성 실패");
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o750));
        }
    }

    let tmp_path = guard.disarm();
    let sensitive_map = scan_file_sensitive(&tmp_path, &ext);
    let sensitive_flags: Vec<String> = sensitive_map.keys().map(|s| (*s).to_string()).collect();
    if !sensitive_flags.is_empty() && matches!(access_level.as_str(), "public" | "internal") {
        let _ = tokio::fs::remove_file(&tmp_path).await;
        let _ = state
            .db
            .insert_audit_log(
                &AuditInput {
                    request_id: ctx.request_id,
                    actor_id: Some(user.id),
                    actor_name: Some(&user.username),
                    actor_role: Some(&user.role),
                    action: "file.upload",
                    target_type: Some("file"),
                    target_id: None,
                    target_name: Some(&clean_name),
                    access_level: Some(&access_level),
                    result: "deny",
                    reason: Some("sensitive_level_required"),
                    ip: ctx.client_ip.as_deref(),
                    user_agent: ctx.user_agent.as_deref(),
                    detail: Some(&json!({ "sensitive": sensitive_map })),
                    summary: "민감정보 포함 파일 등급 상향 필요 거부",
                },
                &state.config.audit_log_file,
            )
            .await;
        return json_err(
            StatusCode::BAD_REQUEST,
            "주민등록번호·카드번호·민감 키워드가 검출되었습니다. 「팀」 이상 등급으로 올려 주세요.",
        );
    }
    let exec_content = ext == "zip" && is_zip_exec_archive(&tmp_path);
    if exec_content && (acting || !can_admin(&user.role) || access_level != "admin-only") {
        let _ = tokio::fs::remove_file(&tmp_path).await;
        return json_err(
            StatusCode::FORBIDDEN,
            "실행 파일이 포함된 압축본은 관리자 전용 등급에서만 올릴 수 있습니다",
        );
    }

    if tokio::fs::rename(&tmp_path, &dest_path).await.is_err() {
        let copied = tokio::fs::copy(&tmp_path, &dest_path).await.is_ok();
        let _ = tokio::fs::remove_file(&tmp_path).await;
        if !copied {
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "파일 이동에 실패했습니다");
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&dest_path, std::fs::Permissions::from_mode(0o640));
    }

    let public_id = Uuid::new_v4();
    let sha256 = sha256_hex_str.unwrap_or_default();
    let (search_tsv, _) = index_text_file(&[&clean_name, &description]);
    let inserted_id = match state
        .db
        .insert_file(&InsertFileInput {
            public_id,
            original_name: &clean_name,
            stored_name: &stored_name,
            ext: &ext,
            mime: verified_mime,
            size_bytes: total_bytes as i64,
            sha256: &sha256,
            description: &description,
            access_level: &access_level,
            team_id,
            uploaded_by: user.id,
            folder_id,
            sensitive_flags: &sensitive_flags,
            exec_content,
            search_tsv: &search_tsv,
        })
        .await
    {
        Ok(id) => id,
        Err(_) => {
            let _ = tokio::fs::remove_file(&dest_path).await;
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "데이터베이스 저장 실패");
        }
    };

    let _ = state
        .db
        .insert_audit_log(
            &AuditInput {
                request_id: ctx.request_id,
                actor_id: Some(user.id),
                actor_name: Some(&user.username),
                actor_role: Some(&user.role),
                action: "file.upload",
                target_type: Some("file"),
                target_id: Some(inserted_id),
                target_name: Some(&clean_name),
                access_level: Some(&access_level),
                result: "allow",
                reason: None,
                ip: ctx.client_ip.as_deref(),
                user_agent: ctx.user_agent.as_deref(),
                detail: Some(&json!({ "size_bytes": total_bytes, "mime": verified_mime })),
                summary: "파일 업로드",
            },
            &state.config.audit_log_file,
        )
        .await;

    (
        StatusCode::CREATED,
        Json(json!({
            "ok": true,
            "public_id": public_id,
            "original_name": clean_name,
            "size_bytes": total_bytes,
            "mime": verified_mime,
        })),
    )
        .into_response()
}

pub async fn get_file_download(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(public_id_str): AxumPath<String>,
) -> Response {
    let via_token = has_api_token_header(&headers);
    let user = if via_token {
        match require_api_token(
            &state,
            &ctx,
            &headers,
            "GET /api/files/{id}/download",
            Some("read"),
        )
        .await
        {
            Ok(tok) => tok.user,
            Err(res) => return res,
        }
    } else {
        match require_gated_api_session(
            &state,
            &ctx,
            &headers,
            "GET /api/files/{id}/download",
            false,
        )
        .await
        {
            Ok(s) => s.user,
            Err(res) => return res,
        }
    };
    let Ok(public_id) = Uuid::parse_str(&public_id_str) else {
        return json_err(StatusCode::NOT_FOUND, "찾을 수 없습니다");
    };
    serve_file_download_for_user(&state, &ctx, &user, public_id).await
}

pub(crate) async fn serve_file_download_for_user(
    state: &AppState,
    ctx: &RequestContext,
    user: &UserRow,
    public_id: Uuid,
) -> Response {
    let Ok(perms) = load_user_perms(state, &user.role).await else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    };
    let Ok(Some(file)) = state.db.find_file_by_public_id(public_id, false).await else {
        return json_err(StatusCode::NOT_FOUND, "찾을 수 없습니다");
    };
    if !can_read_file_effective(state, user, &perms, &file).await.0 {
        return json_err(StatusCode::FORBIDDEN, "권한이 없습니다");
    }
    if file.exec_content || file.scan_status != "clean" {
        return json_err(StatusCode::FORBIDDEN, "현재 다운로드가 제한된 파일입니다");
    }

    let Ok(path) = storage_path_for(&state.config.storage_dir, &file.stored_name) else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    };
    match verify_file_sha256(&path, &file.sha256).await {
        Ok(true) => {}
        Ok(false) => {
            tracing::error!(file_id = file.id, "stored file sha256 mismatch on download");
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "파일 무결성 검증에 실패했습니다");
        }
        Err(_) => return json_err(StatusCode::NOT_FOUND, "저장된 파일을 찾을 수 없습니다"),
    }

    let disposition = build_content_disposition_attachment(&file.original_name);
    let Ok(res) = stream_stored_file_response(&path, &file.mime, file.size_bytes, disposition, false).await else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "파일 스트리밍에 실패했습니다");
    };

    let _ = state
        .db
        .insert_audit_log(
            &AuditInput {
                request_id: ctx.request_id,
                actor_id: Some(user.id),
                actor_name: Some(&user.username),
                actor_role: Some(&user.role),
                action: "file.download",
                target_type: Some("file"),
                target_id: Some(file.id),
                target_name: Some(&file.original_name),
                access_level: Some(&file.access_level),
                result: "allow",
                reason: None,
                ip: ctx.client_ip.as_deref(),
                user_agent: ctx.user_agent.as_deref(),
                detail: None,
                summary: "파일 다운로드",
            },
            &state.config.audit_log_file,
        )
        .await;

    res
}

pub async fn get_file_preview(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(public_id_str): AxumPath<String>,
) -> Response {
    let sess = match require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "GET /api/files/{id}/preview",
        false,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    let Ok(public_id) = Uuid::parse_str(&public_id_str) else {
        return json_err(StatusCode::NOT_FOUND, "찾을 수 없습니다");
    };
    let Ok(perms) = load_user_perms(&state, &sess.user.role).await else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    };
    let Ok(Some(file)) = state.db.find_file_by_public_id(public_id, false).await else {
        return json_err(StatusCode::NOT_FOUND, "찾을 수 없습니다");
    };
    if !can_read_file_effective(&state, &sess.user, &perms, &file).await.0 {
        return json_err(StatusCode::FORBIDDEN, "권한이 없습니다");
    }
    if file.exec_content || file.scan_status != "clean" {
        return (
            StatusCode::OK,
            Json(json!({
                "kind": "none",
                "original_name": file.original_name,
                "message": "이 파일은 보안상 미리보기를 제공하지 않습니다.",
            })),
        )
            .into_response();
    }

    let kind = preview_kind_for_ext(&file.ext);
    match kind {
        "image" | "pdf" | "audio" => (
            StatusCode::OK,
            Json(json!({
                "kind": kind,
                "original_name": file.original_name,
                "mime": file.mime,
                "raw_url": format!("/tbox/api/files/{}/preview/raw", file.public_id),
            })),
        )
            .into_response(),
        "text" | "table" => {
            let Ok(path) = storage_path_for(&state.config.storage_dir, &file.stored_name) else {
                return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
            };
            let max_bytes = if kind == "table" { 262_144 } else { 65_536 };
            let Ok(mut f) = tokio::fs::File::open(&path).await else {
                return json_err(StatusCode::NOT_FOUND, "파일을 찾을 수 없습니다");
            };
            let mut buf = vec![0u8; max_bytes + 1];
            let mut read_total = 0;
            while read_total < buf.len() {
                match f.read(&mut buf[read_total..]).await {
                    Ok(0) => break,
                    Ok(n) => read_total += n,
                    Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "파일 읽기 오류"),
                }
            }
            let truncated = read_total > max_bytes;
            let text_raw = String::from_utf8_lossy(&buf[..read_total.min(max_bytes)]);
            let clean: String = text_raw
                .chars()
                .map(|c| {
                    if c.is_control() && c != '\n' && c != '\r' && c != '\t' {
                        '\u{FFFD}'
                    } else {
                        c
                    }
                })
                .collect();

            if kind == "table" {
                let rows: Vec<Vec<String>> = clean
                    .lines()
                    .take(200)
                    .map(|line| {
                        line.split(',')
                            .take(50)
                            .map(|cell| cell.trim().to_string())
                            .collect()
                    })
                    .collect();
                (
                    StatusCode::OK,
                    Json(json!({
                        "kind": "table",
                        "original_name": file.original_name,
                        "rows": rows,
                        "truncated": truncated || clean.lines().count() > 200,
                    })),
                )
                    .into_response()
            } else {
                (
                    StatusCode::OK,
                    Json(json!({
                        "kind": "text",
                        "original_name": file.original_name,
                        "content": clean,
                        "truncated": truncated,
                    })),
                )
                    .into_response()
            }
        }
        _ => (
            StatusCode::OK,
            Json(json!({
                "kind": kind,
                "original_name": file.original_name,
                "message": "이 파일 형식은 다운로드 후 전용 앱에서 확인해 주세요.",
            })),
        )
            .into_response(),
    }
}

pub async fn get_file_preview_raw(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(public_id_str): AxumPath<String>,
) -> Response {
    let sess = match require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "GET /api/files/{id}/preview/raw",
        false,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    let Ok(public_id) = Uuid::parse_str(&public_id_str) else {
        return json_err(StatusCode::NOT_FOUND, "찾을 수 없습니다");
    };
    let Ok(perms) = load_user_perms(&state, &sess.user.role).await else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    };
    let Ok(Some(file)) = state.db.find_file_by_public_id(public_id, false).await else {
        return json_err(StatusCode::NOT_FOUND, "찾을 수 없습니다");
    };
    if !can_read_file_effective(&state, &sess.user, &perms, &file).await.0 {
        return json_err(StatusCode::FORBIDDEN, "권한이 없습니다");
    }
    if file.exec_content || file.scan_status != "clean" {
        return json_err(StatusCode::FORBIDDEN, "미리보기를 제공할 수 없습니다");
    }

    if !matches!(preview_kind_for_ext(&file.ext), "image" | "pdf" | "audio") {
        return json_err(StatusCode::BAD_REQUEST, "인라인 미리보기 대상 형식이 아닙니다");
    }

    let Ok(path) = storage_path_for(&state.config.storage_dir, &file.stored_name) else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    };
    match verify_file_sha256(&path, &file.sha256).await {
        Ok(true) => {}
        _ => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "파일 무결성 오류"),
    }

    stream_stored_file_response(
        &path,
        &file.mime,
        file.size_bytes,
        "inline".to_string(),
        true,
    )
    .await
    .unwrap_or_else(|_| json_err(StatusCode::INTERNAL_SERVER_ERROR, "스트리밍 오류"))
}

pub async fn patch_file(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(public_id_str): AxumPath<String>,
    Json(payload): Json<FileUpdateRequest>,
) -> Response {
    let sess = match require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "PATCH /api/files/{id}",
        true,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    let Ok(public_id) = Uuid::parse_str(&public_id_str) else {
        return json_err(StatusCode::NOT_FOUND, "찾을 수 없습니다");
    };
    let Ok(perms) = load_user_perms(&state, &sess.user.role).await else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    };
    let Ok(Some(file)) = state.db.find_file_by_public_id(public_id, false).await else {
        return json_err(StatusCode::NOT_FOUND, "찾을 수 없습니다");
    };
    if !can_edit_file_effective(&state, &sess.user, &file).await {
        return json_err(StatusCode::FORBIDDEN, "권한이 없습니다");
    }
    if moa_core::authz::requires_reauth("file.delete", "DELETE /api/files/{id}", &sess.origin)
        && !sess.reauth_fresh
    {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({
                "error": "관리 기능을 쓰려면 비밀번호를 다시 확인해야 합니다",
                "next": "reauth",
            })),
        )
            .into_response();
    }

    let next_name = match payload.original_name.as_deref() {
        Some(raw) => match sanitize_original_name(raw) {
            Ok((clean, next_ext)) if next_ext == file.ext => clean,
            Ok(_) => {
                return json_err(
                    StatusCode::BAD_REQUEST,
                    "파일 확장자는 변경할 수 없습니다",
                );
            }
            Err(err) => {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(ErrorBody {
                        error: err.public_message(),
                    }),
                )
                    .into_response();
            }
        },
        None => file.original_name.clone(),
    };

    let next_desc = match payload.description.as_deref() {
        Some(d) => {
            let trimmed = d.trim();
            if trimmed.chars().count() > 500
                || trimmed
                    .chars()
                    .any(|c| c.is_control() && c != '\n' && c != '\r' && c != '\t')
            {
                return json_err(StatusCode::BAD_REQUEST, "설명이 올바르지 않습니다");
            }
            trimmed.to_string()
        }
        None => file.description.clone(),
    };

    let next_level = payload
        .access_level
        .as_deref()
        .unwrap_or(&file.access_level);
    if file.exec_content && next_level != file.access_level {
        return json_err(StatusCode::BAD_REQUEST, "실행 포함 파일의 등급은 변경할 수 없습니다");
    }
    let candidate_team = if payload.access_level.is_some() || payload.team_id.is_some() {
        payload.team_id
    } else {
        file.team_id
    };
    let next_team =
        match validate_level_and_team(&state, &sess.user, &perms, next_level, candidate_team).await
        {
            Ok(tid) => tid,
            Err((st, msg)) => return json_err(st, msg),
        };

    let next_folder = match payload.folder_id {
        Some(fid) => fid,
        None => file.folder_id,
    };
    if let Some(fid) = next_folder {
        let Ok(Some(folder)) = state.db.find_folder(fid).await else {
            return json_err(StatusCode::NOT_FOUND, "대상 폴더를 찾을 수 없습니다");
        };
        if !can_folder_put_effective(&state, &sess.user, &perms, &folder).await
            || (folder.access_level != LEVEL_PRIVATE
                && !can_edit_or_delete_item(
                    &sess.user.role,
                    sess.user.id,
                    sess.user.team_id,
                    &folder.access_level,
                    folder.team_id,
                    folder.created_by,
                ))
        {
            return json_err(StatusCode::FORBIDDEN, "대상 폴더 권한이 없습니다");
        }
        if !folder_fits_under(&folder.access_level, folder.team_id, next_level, next_team) {
            return json_err(
                StatusCode::BAD_REQUEST,
                "파일 등급은 폴더 등급보다 넓을 수 없습니다",
            );
        }
    }

    let (next_tsv, _) = index_text_file(&[&next_name, &next_desc]);
    if state
        .db
        .update_file_meta(
            file.id,
            &next_name,
            &next_desc,
            next_level,
            next_team,
            next_folder,
            &next_tsv,
        )
        .await
        .is_err()
    {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "파일 수정 실패");
    }

    let _ = state
        .db
        .insert_audit_log(
            &AuditInput {
                request_id: ctx.request_id,
                actor_id: Some(sess.user.id),
                actor_name: Some(&sess.user.username),
                actor_role: Some(&sess.user.role),
                action: "file.update",
                target_type: Some("file"),
                target_id: Some(file.id),
                target_name: Some(&next_name),
                access_level: Some(next_level),
                result: "allow",
                reason: None,
                ip: ctx.client_ip.as_deref(),
                user_agent: ctx.user_agent.as_deref(),
                detail: None,
                summary: "파일 정보 수정",
            },
            &state.config.audit_log_file,
        )
        .await;

    (StatusCode::OK, Json(json!({ "ok": true }))).into_response()
}

pub async fn delete_file(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(public_id_str): AxumPath<String>,
) -> Response {
    let sess = match require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "DELETE /api/files/{id}",
        true,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    let Ok(public_id) = Uuid::parse_str(&public_id_str) else {
        return json_err(StatusCode::NOT_FOUND, "찾을 수 없습니다");
    };
    let Ok(_perms) = load_user_perms(&state, &sess.user.role).await else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    };
    let Ok(Some(file)) = state.db.find_file_by_public_id(public_id, false).await else {
        return json_err(StatusCode::NOT_FOUND, "찾을 수 없습니다");
    };
    if !can_edit_file_effective(&state, &sess.user, &file).await {
        return json_err(StatusCode::FORBIDDEN, "권한이 없습니다");
    }
    if moa_core::authz::requires_reauth("file.delete", "DELETE /api/files/{id}", &sess.origin)
        && !sess.reauth_fresh
    {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({
                "error": "관리 기능을 쓰려면 비밀번호를 다시 확인해야 합니다",
                "next": "reauth",
            })),
        )
            .into_response();
    }

    if state.db.soft_delete_file(file.id, sess.user.id).await.is_err() {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "삭제 실패");
    }

    let _ = state
        .db
        .insert_audit_log(
            &AuditInput {
                request_id: ctx.request_id,
                actor_id: Some(sess.user.id),
                actor_name: Some(&sess.user.username),
                actor_role: Some(&sess.user.role),
                action: "file.delete",
                target_type: Some("file"),
                target_id: Some(file.id),
                target_name: Some(&file.original_name),
                access_level: Some(&file.access_level),
                result: "allow",
                reason: None,
                ip: ctx.client_ip.as_deref(),
                user_agent: ctx.user_agent.as_deref(),
                detail: None,
                summary: "파일 삭제 (휴지통 이동)",
            },
            &state.config.audit_log_file,
        )
        .await;

    (StatusCode::OK, Json(json!({ "ok": true }))).into_response()
}

pub async fn get_trash(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let sess = match require_gated_api_session(&state, &ctx, &headers, "GET /api/files/trash", false)
        .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    let Ok(all) = state.db.list_trash_files().await else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    };

    let is_adm = can_admin(&sess.user.role);
    let items: Vec<serde_json::Value> = all
        .into_iter()
        .filter(|f| {
            if f.access_level == LEVEL_PRIVATE {
                f.uploaded_by == sess.user.id
            } else {
                is_adm || f.uploaded_by == sess.user.id
            }
        })
        .map(|f| serialize_file_item(&f, &sess.user))
        .collect();

    (StatusCode::OK, Json(json!({ "items": items }))).into_response()
}

pub async fn post_restore_file(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(public_id_str): AxumPath<String>,
) -> Response {
    let sess = match require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "POST /api/files/{id}/restore",
        true,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    let Ok(public_id) = Uuid::parse_str(&public_id_str) else {
        return json_err(StatusCode::NOT_FOUND, "찾을 수 없습니다");
    };
    let Ok(Some(file)) = state.db.find_file_by_public_id(public_id, true).await else {
        return json_err(StatusCode::NOT_FOUND, "찾을 수 없습니다");
    };
    if file.deleted_at.is_none() {
        return json_err(StatusCode::BAD_REQUEST, "휴지통에 있는 파일이 아닙니다");
    }
    let can_restore = if file.access_level == LEVEL_PRIVATE {
        file.uploaded_by == sess.user.id
    } else {
        can_admin(&sess.user.role) || file.uploaded_by == sess.user.id
    };
    if !can_restore {
        return json_err(StatusCode::FORBIDDEN, "권한이 없습니다");
    }

    if state.db.restore_file(file.id).await.is_err() {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "복구 실패");
    }

    let _ = state
        .db
        .insert_audit_log(
            &AuditInput {
                request_id: ctx.request_id,
                actor_id: Some(sess.user.id),
                actor_name: Some(&sess.user.username),
                actor_role: Some(&sess.user.role),
                action: "file.restore",
                target_type: Some("file"),
                target_id: Some(file.id),
                target_name: Some(&file.original_name),
                access_level: Some(&file.access_level),
                result: "allow",
                reason: None,
                ip: ctx.client_ip.as_deref(),
                user_agent: ctx.user_agent.as_deref(),
                detail: None,
                summary: "파일 복구",
            },
            &state.config.audit_log_file,
        )
        .await;

    (StatusCode::OK, Json(json!({ "ok": true }))).into_response()
}

pub async fn post_create_share(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(public_id_str): AxumPath<String>,
    Json(payload): Json<ShareCreateRequest>,
) -> Response {
    let sess = match require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "POST /api/files/{id}/share",
        true,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    let Ok(public_id) = Uuid::parse_str(&public_id_str) else {
        return json_err(StatusCode::NOT_FOUND, "찾을 수 없습니다");
    };
    if !(1..=168).contains(&payload.expires_hours) {
        return json_err(StatusCode::BAD_REQUEST, "만료 시간은 1~168시간(최대 7일)이어야 합니다");
    }
    if !(1..=10).contains(&payload.max_downloads) {
        return json_err(StatusCode::BAD_REQUEST, "최대 다운로드 횟수는 1~10회여야 합니다");
    }
    let reason = payload
        .reason_text
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if let Some(r) = reason {
        if r.chars().count() > 500 || r.chars().any(char::is_control) {
            return json_err(StatusCode::BAD_REQUEST, "메모는 500자 이하 일반 텍스트여야 합니다");
        }
    }

    let Ok(perms) = load_user_perms(&state, &sess.user.role).await else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    };
    let Ok(Some(file)) = state.db.find_file_by_public_id(public_id, false).await else {
        return json_err(StatusCode::NOT_FOUND, "찾을 수 없습니다");
    };
    let (may_read, _) = can_read_file_effective(&state, &sess.user, &perms, &file).await;
    if !may_read
        || !can_edit_or_delete_item(
            &sess.user.role,
            sess.user.id,
            sess.user.team_id,
            &file.access_level,
            file.team_id,
            file.uploaded_by,
        )
    {
        return json_err(StatusCode::FORBIDDEN, "공유 링크를 만들 권한이 없습니다");
    }
    if file.exec_content || file.scan_status != "clean" {
        return json_err(StatusCode::BAD_REQUEST, "이 파일에는 공유 링크를 만들 수 없습니다");
    }

    let mut raw = [0u8; 32];
    OsRng.fill_bytes(&mut raw);
    let token = URL_SAFE_NO_PAD.encode(raw);
    let token_hash = sha256_hex(token.as_bytes());

    let (share_id, expires_at) = match state
        .db
        .create_share_link(
            &token_hash,
            file.id,
            sess.user.id,
            payload.expires_hours,
            payload.max_downloads,
            reason,
        )
        .await
    {
        Ok(res) => res,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "공유 링크 생성 실패"),
    };

    let _ = state
        .db
        .insert_audit_log(
            &AuditInput {
                request_id: ctx.request_id,
                actor_id: Some(sess.user.id),
                actor_name: Some(&sess.user.username),
                actor_role: Some(&sess.user.role),
                action: "share.create",
                target_type: Some("file"),
                target_id: Some(file.id),
                target_name: Some(&file.original_name),
                access_level: Some(&file.access_level),
                result: "allow",
                reason: None,
                ip: ctx.client_ip.as_deref(),
                user_agent: ctx.user_agent.as_deref(),
                detail: Some(&json!({
                    "share_id": share_id,
                    "expires_hours": payload.expires_hours,
                    "max_downloads": payload.max_downloads,
                })),
                summary: "공유 링크 생성",
            },
            &state.config.audit_log_file,
        )
        .await;

    let path = format!("/s/{token}");
    let share_url = format!("{}{path}", state.config.app_url.trim_end_matches('/'));
    (
        StatusCode::CREATED,
        Json(json!({
            "ok": true,
            "id": share_id,
            "share_url": share_url,
            "share_path": path,
            "expires_at": expires_at,
            "max_downloads": payload.max_downloads,
        })),
    )
        .into_response()
}

pub async fn get_file_shares(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(public_id_str): AxumPath<String>,
) -> Response {
    let sess = match require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "GET /api/files/{id}/shares",
        false,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    let Ok(public_id) = Uuid::parse_str(&public_id_str) else {
        return json_err(StatusCode::NOT_FOUND, "찾을 수 없습니다");
    };
    let Ok(perms) = load_user_perms(&state, &sess.user.role).await else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    };
    let Ok(Some(file)) = state.db.find_file_by_public_id(public_id, false).await else {
        return json_err(StatusCode::NOT_FOUND, "찾을 수 없습니다");
    };
    if !can_read_file_effective(&state, &sess.user, &perms, &file).await.0 {
        return json_err(StatusCode::FORBIDDEN, "권한이 없습니다");
    }

    let Ok(rows) = state.db.list_share_links_for_file(file.id).await else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    };
    let is_adm = can_admin(&sess.user.role);
    let visible: Vec<_> = rows
        .into_iter()
        .filter(|s| is_adm || s.created_by == sess.user.id)
        .collect();
    (StatusCode::OK, Json(json!({ "shares": visible }))).into_response()
}

pub async fn get_shares(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let sess = match require_gated_api_session(&state, &ctx, &headers, "GET /api/shares", false)
        .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    let is_adm = can_admin(&sess.user.role);
    let Ok(rows) = state
        .db
        .list_share_links_visible_to(sess.user.id, is_adm)
        .await
    else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    };
    (StatusCode::OK, Json(json!({ "shares": rows }))).into_response()
}

pub async fn post_revoke_share(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(share_id): AxumPath<i64>,
) -> Response {
    let sess = match require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "DELETE /api/shares/{num}",
        true,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };

    let Ok(Some((share, file))) = state.db.find_share_link_with_file(share_id).await else {
        return json_err(StatusCode::NOT_FOUND, "찾을 수 없습니다");
    };
    let can_revoke = if file.access_level == LEVEL_PRIVATE {
        share.created_by == sess.user.id
    } else {
        can_admin(&sess.user.role) || share.created_by == sess.user.id
    };
    if !can_revoke {
        return json_err(StatusCode::FORBIDDEN, "권한이 없습니다");
    }

    if state.db.revoke_share_link(share.id, sess.user.id).await.is_err() {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "회수 실패");
    }

    let _ = state
        .db
        .insert_audit_log(
            &AuditInput {
                request_id: ctx.request_id,
                actor_id: Some(sess.user.id),
                actor_name: Some(&sess.user.username),
                actor_role: Some(&sess.user.role),
                action: "share.revoke",
                target_type: Some("file"),
                target_id: Some(file.id),
                target_name: Some(&file.original_name),
                access_level: Some(&file.access_level),
                result: "allow",
                reason: None,
                ip: ctx.client_ip.as_deref(),
                user_agent: ctx.user_agent.as_deref(),
                detail: Some(&json!({ "share_id": share.id })),
                summary: "공유 링크 회수",
            },
            &state.config.audit_log_file,
        )
        .await;

    (StatusCode::OK, Json(json!({ "ok": true }))).into_response()
}

pub async fn get_share_download(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    AxumPath(token): AxumPath<String>,
) -> Response {
    if token.len() != 43
        || !token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        return json_err(StatusCode::NOT_FOUND, "찾을 수 없습니다");
    }

    let token_hash = sha256_hex(token.as_bytes());
    let outcome = match state.db.consume_share_link_download(&token_hash).await {
        Ok(o) => o,
        Err(_) => return json_err(StatusCode::NOT_FOUND, "찾을 수 없습니다"),
    };

    match outcome {
        ShareConsumeOutcome::Denied {
            reason,
            target_type,
            target_id,
            target_name,
            access_level,
            detail,
        } => {
            let _ = state
                .db
                .insert_audit_log(
                    &AuditInput {
                        request_id: ctx.request_id,
                        actor_id: None,
                        actor_name: None,
                        actor_role: None,
                        action: "share.download",
                        target_type: Some(target_type),
                        target_id,
                        target_name: target_name.as_deref(),
                        access_level: access_level.as_deref(),
                        result: "deny",
                        reason: Some(reason),
                        ip: ctx.client_ip.as_deref(),
                        user_agent: ctx.user_agent.as_deref(),
                        detail: Some(&detail),
                        summary: "공유 링크 다운로드 거부",
                    },
                    &state.config.audit_log_file,
                )
                .await;
            json_err(StatusCode::NOT_FOUND, "찾을 수 없습니다")
        }
        ShareConsumeOutcome::Allowed(info) => {
            let Ok(path) = storage_path_for(&state.config.storage_dir, &info.stored_name) else {
                return json_err(StatusCode::NOT_FOUND, "찾을 수 없습니다");
            };
            if !matches!(verify_file_sha256(&path, &info.sha256).await, Ok(true)) {
                return json_err(StatusCode::NOT_FOUND, "찾을 수 없습니다");
            }
            let disposition = build_content_disposition_attachment(&info.original_name);
            let Ok(res) =
                stream_stored_file_response(&path, &info.mime, info.size_bytes, disposition, false)
                    .await
            else {
                return json_err(StatusCode::NOT_FOUND, "찾을 수 없습니다");
            };

            let _ = state
                .db
                .insert_audit_log(
                    &AuditInput {
                        request_id: ctx.request_id,
                        actor_id: None,
                        actor_name: None,
                        actor_role: None,
                        action: "share.download",
                        target_type: Some("file"),
                        target_id: Some(info.file_id),
                        target_name: Some(&info.original_name),
                        access_level: Some(&info.access_level),
                        result: "allow",
                        reason: None,
                        ip: ctx.client_ip.as_deref(),
                        user_agent: ctx.user_agent.as_deref(),
                        detail: Some(&json!({
                            "share_id": info.share_id,
                            "issued_by": info.issued_by,
                        })),
                        summary: "공유 링크로 파일 다운로드",
                    },
                    &state.config.audit_log_file,
                )
                .await;

            res
        }
    }
}

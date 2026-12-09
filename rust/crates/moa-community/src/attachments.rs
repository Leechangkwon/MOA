use std::collections::HashMap;
use std::path::{Path, PathBuf};

use axum::body::Body;
use axum::extract::{Extension, Multipart, Path as AxumPath, State};
use axum::http::header::{
    CACHE_CONTROL, CONTENT_DISPOSITION, CONTENT_LENGTH, CONTENT_SECURITY_POLICY, CONTENT_TYPE,
    REFERRER_POLICY, RETRY_AFTER, X_CONTENT_TYPE_OPTIONS, X_FRAME_OPTIONS,
};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use uuid::Uuid;

use moa_core::security::constant_time_eq;
use moa_core::sensitive::scan_file_sensitive;
use moa_core::storage::{is_valid_stored_name, new_stored_name, tmp_dir_for};
use moa_core::upload::{
    sanitize_original_name, verify_magic_and_mime, ALLOWED_EXT, BLOCKED_EXT,
    MAX_DAILY_QUOTA_BYTES, MAX_UPLOAD_BYTES, SAMPLE_WINDOW_BYTES,
};
use moa_core::RequestContext;

use crate::anon::{community_anon_audit_detail, community_page_is_anon};
use crate::authz::{self, AuthUser};
use crate::context::{audit_community, json_err, parse_uuid_str, require_community, CommunityState};
use crate::shared_sql::{
    community_page_row, community_page_row_sql, effective_share_viewer_id, load_user_permissions,
    PageRow,
};

const ATTACHMENT_TITLES_MAX: i64 = 500;
const ATTACHMENTS_AREA: &str = "attachments";

fn target_title(title: &str) -> String {
    title.chars().take(30).collect()
}

fn to_authz_page(row: &PageRow) -> authz::PageRow {
    authz::PageRow {
        id: row.id,
        space_id: row.space_id,
        space_kind: row.space_kind.clone(),
        space_owner_user_id: row.space_owner_user_id,
        space_team_id: row.space_team_id,
        space_owner_team_id: row.owner_team_id,
        space_access_level: Some(row.space_access_level.clone()),
        space_is_active: row.space_is_active,
        space_board_kind: row.space_board_kind.clone().unwrap_or_default(),
        space_area: row.space_area.clone(),
        author_id: row.author_id,
        visibility: row.visibility.clone(),
        published_from: row.published_from.clone(),
        published_at: row.published_at,
        published_board_id: row.published_board_id,
        pub_kind: row.pub_kind.clone(),
        pub_access_level: row.pub_access_level.clone(),
        pub_team_id: row.pub_team_id,
        pub_is_active: row.pub_is_active.unwrap_or(false),
        pub_board_kind: row.pub_board_kind.clone(),
        pub_area: row.pub_area.clone(),
        deleted_at: row.deleted_at,
        hidden_at: row.hidden_at,
        purged_at: row.purged_at,
        share_level: row.share_level.clone(),
        share_user_id: row.share_user_id,
        database_id: row.database_id,
        dbself_public_id: row.db_self_public_id.map(|u| u.to_string()),
        dbself_purpose: row.db_self_purpose.clone(),
        form_view_id: row.form_view_id.clone(),
        form_direct_share: row.form_direct_share,
        web_publish_allowed: row.web_publish_allowed,
        ai_excluded: false,
        ai_allowed_version: row.ai_allowed_version.map(|v| v as i64),
        doc_version: row.doc_version as i64,
        ..Default::default()
    }
}

fn is_attachment_image_mime(mime: &str) -> bool {
    matches!(mime, "image/png" | "image/jpeg" | "image/gif")
}

fn is_attachment_wide(row: &PageRow) -> bool {
    if row.space_kind == "team" {
        return false;
    }
    if row.space_kind != "personal" {
        return true;
    }
    if row.visibility == "published" {
        return true;
    }
    let auth_row = to_authz_page(row);
    match authz::base_visibility(&auth_row) {
        Some("private") | Some("team") => false,
        _ => true,
    }
}

fn initial_scan_status() -> &'static str {
    if std::env::var("SCAN_ENABLED").as_deref() == Ok("1") {
        "pending"
    } else {
        "clean"
    }
}

fn reason_message(reason: &str) -> String {
    match reason {
        "no_file" => "file 필드에 파일이 없습니다".to_string(),
        "upload_error" => {
            "업로드 요청의 형식이 올바르지 않습니다 (multipart/form-data 로 file 하나를 보냅니다)"
                .to_string()
        }
        "empty_file" => "빈 파일(0바이트)은 올릴 수 없습니다".to_string(),
        "too_large" => "파일이 100MB 를 넘습니다".to_string(),
        "quota_exceeded" => "오늘 업로드 총량(2GB)을 넘었습니다".to_string(),
        "double_extension" => "이중 확장자 파일은 올릴 수 없습니다".to_string(),
        "ext_not_allowed" => {
            format!("허용되지 않는 확장자입니다 (허용: {})", ALLOWED_EXT.join(" "))
        }
        "mime_mismatch" => "파일 내용이 확장자와 다릅니다".to_string(),
        "zip_blocked_entry" => "압축본 안에 실행 파일이나 스크립트가 있어 올릴 수 없습니다".to_string(),
        "zip_bad_path" => {
            "압축본 안에 올바르지 않은 경로(상위 폴더로 나가는 경로·절대 경로)가 있습니다".to_string()
        }
        "zip_bomb" => "압축본을 풀었을 때의 크기나 항목 수가 한도를 넘습니다".to_string(),
        "zip_unreadable" => "압축본을 읽을 수 없습니다 — 손상됐거나 지원하지 않는 형식입니다".to_string(),
        "nested_zip" => "압축본 안에 다른 압축본이 있어 올릴 수 없습니다".to_string(),
        "pdf_active_content" => {
            "PDF 에 실행되는 내용(자바스크립트·자동 실행)이 있어 올릴 수 없습니다".to_string()
        }
        "hwp_not_hwp" => "HWP 형식이 아닌 파일입니다".to_string(),
        "sensitive_level_required" => {
            "주민등록번호·카드번호·민감 키워드가 검출되었습니다. 「팀」 이상 등급으로 올려 주세요."
                .to_string()
        }
        _ => "요청이 올바르지 않습니다".to_string(),
    }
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

fn attachment_dest_path(storage_dir: &Path, stored_name: &str) -> Result<PathBuf, &'static str> {
    if !is_valid_stored_name(stored_name) {
        return Err("invalid_stored_name");
    }
    let att_root = storage_dir.join(ATTACHMENTS_AREA);
    std::fs::create_dir_all(&att_root).map_err(|_| "storage_dir_error")?;
    let canonical_root = std::fs::canonicalize(&att_root).map_err(|_| "storage_dir_error")?;
    let sub = canonical_root.join(&stored_name[0..2]);
    std::fs::create_dir_all(&sub).map_err(|_| "storage_dir_error")?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&att_root, std::fs::Permissions::from_mode(0o750));
        let _ = std::fs::set_permissions(&sub, std::fs::Permissions::from_mode(0o750));
    }
    let canonical_sub = std::fs::canonicalize(&sub).map_err(|_| "storage_dir_error")?;
    if !canonical_sub.starts_with(&canonical_root) {
        return Err("path_escape");
    }
    Ok(canonical_sub.join(stored_name))
}

fn attachment_read_path(storage_dir: &Path, stored_name: &str) -> Result<PathBuf, &'static str> {
    if !is_valid_stored_name(stored_name) {
        return Err("invalid_stored_name");
    }
    let att_root = storage_dir.join(ATTACHMENTS_AREA);
    let canonical_root = std::fs::canonicalize(&att_root).map_err(|_| "file_missing")?;
    let sub = canonical_root.join(&stored_name[0..2]);
    let canonical_sub = std::fs::canonicalize(&sub).map_err(|_| "file_missing")?;
    if !canonical_sub.starts_with(&canonical_root) {
        return Err("file_missing");
    }
    Ok(canonical_sub.join(stored_name))
}

async fn verify_file_sha256(path: &Path, expected_hex: &str) -> Result<bool, ()> {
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
    Ok(constant_time_eq(
        &computed,
        &expected_hex.to_ascii_lowercase(),
    ))
}

fn inspect_zip_attachment(path: &Path) -> Result<(), &'static str> {
    let file = std::fs::File::open(path).map_err(|_| "zip_unreadable")?;
    let mut archive = zip::ZipArchive::new(file).map_err(|_| "zip_unreadable")?;
    if archive.len() > 2000 {
        return Err("zip_bomb");
    }
    let mut total_uncompressed: u64 = 0;
    for idx in 0..archive.len() {
        let entry = archive.by_index(idx).map_err(|_| "zip_unreadable")?;
        let name = entry.name();
        if name.starts_with('/') || name.starts_with('\\') || name.contains("..") {
            return Err("zip_bad_path");
        }
        total_uncompressed = total_uncompressed.saturating_add(entry.size());
        if total_uncompressed > 500 * 1024 * 1024 {
            return Err("zip_bomb");
        }
        if entry.is_dir() {
            continue;
        }
        if let Some(ext) = name
            .rsplit(['/', '\\'])
            .next()
            .and_then(|base| base.rsplit('.').next())
        {
            let low = ext.to_ascii_lowercase();
            if low == "zip" || low == "jar" {
                return Err("nested_zip");
            }
            if BLOCKED_EXT.contains(&low.as_str()) {
                return Err("zip_blocked_entry");
            }
        }
    }
    Ok(())
}

fn strip_png_metadata(bytes: &[u8]) -> Option<Vec<u8>> {
    const SIG: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
    if bytes.len() < 8 || &bytes[..8] != SIG {
        return None;
    }
    let mut out = Vec::with_capacity(bytes.len());
    out.extend_from_slice(SIG);
    let mut pos = 8usize;
    while pos + 12 <= bytes.len() {
        let size = u32::from_be_bytes([bytes[pos], bytes[pos + 1], bytes[pos + 2], bytes[pos + 3]])
            as usize;
        let ctype = &bytes[pos + 4..pos + 8];
        if size > bytes.len() - pos - 12 || !ctype.iter().all(u8::is_ascii_alphabetic) {
            return None;
        }
        let chunk = &bytes[pos..pos + 12 + size];
        pos += 12 + size;
        if matches!(ctype, b"tEXt" | b"zTXt" | b"iTXt" | b"eXIf" | b"tIME") {
            continue;
        }
        out.extend_from_slice(chunk);
        if ctype == b"IEND" {
            return Some(out);
        }
    }
    None
}

fn strip_jpeg_metadata(bytes: &[u8]) -> Option<Vec<u8>> {
    if bytes.len() < 4 || bytes[0] != 0xFF || bytes[1] != 0xD8 {
        return None;
    }
    let mut head = Vec::with_capacity(64);
    head.extend_from_slice(&[0xFF, 0xD8]);
    let mut body = Vec::with_capacity(bytes.len());
    let mut pos = 2usize;
    let mut seen_other = false;

    while pos < bytes.len() {
        if bytes[pos] != 0xFF {
            return None;
        }
        while pos < bytes.len() && bytes[pos] == 0xFF {
            pos += 1;
        }
        if pos >= bytes.len() {
            return None;
        }
        let marker = bytes[pos];
        pos += 1;
        if marker == 0xD9 {
            head.extend_from_slice(&body);
            head.extend_from_slice(&[0xFF, 0xD9]);
            return Some(head);
        }
        if marker == 0x01 || (0xD0..=0xD7).contains(&marker) {
            body.push(0xFF);
            body.push(marker);
            continue;
        }
        if marker == 0xD8 || pos + 2 > bytes.len() {
            return None;
        }
        let seg_len = u16::from_be_bytes([bytes[pos], bytes[pos + 1]]) as usize;
        if seg_len < 2 || pos + seg_len > bytes.len() {
            return None;
        }
        let payload = &bytes[pos + 2..pos + seg_len];
        let segment = &bytes[pos..pos + seg_len];
        pos += seg_len;

        if (0xE0..=0xEF).contains(&marker) {
            let keep = marker == 0xE0
                || marker == 0xEE
                || (marker == 0xE2 && payload.starts_with(b"ICC_PROFILE\0"));
            if !keep {
                continue;
            }
            if marker == 0xE0 && !seen_other {
                head.push(0xFF);
                head.push(marker);
                head.extend_from_slice(segment);
            } else {
                body.push(0xFF);
                body.push(marker);
                body.extend_from_slice(segment);
            }
            continue;
        }
        if marker == 0xFE {
            continue;
        }
        seen_other = true;
        body.push(0xFF);
        body.push(marker);
        body.extend_from_slice(segment);

        if marker == 0xDA {
            let start = pos;
            loop {
                let rel = bytes[pos..].iter().position(|&b| b == 0xFF)?;
                let ff = pos + rel;
                if ff + 1 >= bytes.len() {
                    return None;
                }
                let next = bytes[ff + 1];
                if next == 0x00 || (0xD0..=0xD7).contains(&next) {
                    pos = ff + 2;
                    continue;
                }
                if next == 0xFF {
                    pos = ff + 1;
                    continue;
                }
                body.extend_from_slice(&bytes[start..ff]);
                pos = ff;
                break;
            }
        }
    }
    None
}

fn header_clean_name(original_name: &str) -> String {
    let base = original_name
        .replace('\\', "/")
        .rsplit('/')
        .next()
        .unwrap_or("")
        .chars()
        .filter(|c| !c.is_control())
        .collect::<String>();
    let trimmed = base.trim();
    if trimmed.is_empty() {
        "download".to_string()
    } else {
        trimmed.to_string()
    }
}

fn ascii_fallback_name(name: &str) -> String {
    let mut out = String::new();
    let mut prev_underscore = false;
    for c in name.chars() {
        if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
            out.push(c);
            prev_underscore = false;
        } else if !prev_underscore {
            out.push('_');
            prev_underscore = true;
        }
    }
    let trimmed = out.trim_matches('_');
    if trimmed.is_empty() || !trimmed.bytes().any(|b| b.is_ascii_alphanumeric()) {
        return "download".to_string();
    }
    let prefixed = if trimmed.starts_with('.') {
        format!("download{trimmed}")
    } else {
        trimmed.to_string()
    };
    prefixed.chars().take(100).collect()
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

fn build_disposition(kind: &str, original_name: &str) -> String {
    let clean = header_clean_name(original_name);
    let ascii = ascii_fallback_name(&clean);
    let encoded = percent_encode_utf8(&clean);
    format!("{kind}; filename=\"{ascii}\"; filename*=UTF-8''{encoded}")
}

// ─────────────────────────────────────────────────────────────────────────────
// 1. attachments_upload (POST /api/pages/{id}/attachments)
// ─────────────────────────────────────────────────────────────────────────────

async fn deny_upload_response(
    state: &CommunityState,
    ctx: &RequestContext,
    actor: &moa_db::models::UserRow,
    page_id: i64,
    page_title: &str,
    cause: &str,
    status: StatusCode,
    name: Option<&str>,
    extra: Option<Value>,
) -> Response {
    let mut det = Map::new();
    det.insert("page_title".to_string(), json!(page_title));
    det.insert("page_id".to_string(), json!(page_id));
    det.insert("cause".to_string(), json!(cause));
    if let Some(Value::Object(ex)) = extra {
        for (k, v) in ex {
            det.insert(k, v);
        }
    }
    let det_val = Value::Object(det);
    audit_community(
        state,
        ctx,
        Some(actor),
        "attachment.upload",
        Some("page_attachment"),
        None,
        name,
        "deny",
        Some("refused"),
        Some(&det_val),
        "첨부 파일 업로드 거부",
    )
    .await;
    match status {
        StatusCode::NOT_FOUND => json_err(StatusCode::NOT_FOUND, authz::MSG_NOT_FOUND),
        StatusCode::FORBIDDEN => json_err(StatusCode::FORBIDDEN, authz::MSG_FORBIDDEN),
        _ => (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": reason_message(cause), "reason": cause })),
        )
            .into_response(),
    }
}

/// Uploads a page-scoped attachment (`POST /api/pages/{id}/attachments`).
pub async fn attachments_upload(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(id_str): AxumPath<String>,
    mut multipart: Multipart,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.write",
        "POST /api/pages/{id}/attachments",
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
        return json_err(StatusCode::NOT_FOUND, authz::MSG_NOT_FOUND);
    };

    let pool = state.db.pool();
    let row = match community_page_row(pool, public_id, &session.user).await {
        Ok(Some(r)) => r,
        Ok(None) => return json_err(StatusCode::NOT_FOUND, authz::MSG_NOT_FOUND),
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let perms = match load_user_permissions(pool, &session.user.role).await {
        Ok(p) => p,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let page_id = row.id;
    let page_title = target_title(&row.title);
    let auth_u = AuthUser::from(&session.user);
    let auth_row = to_authz_page(&row);

    let (may_upload, upload_code) = authz::decide_attachment_upload(&auth_u, &auth_row, &perms);
    if !may_upload {
        let status = if authz::decide_page_read(&auth_u, &auth_row, &perms).0 {
            StatusCode::FORBIDDEN
        } else {
            StatusCode::NOT_FOUND
        };
        return deny_upload_response(
            &state,
            &ctx,
            &session.user,
            page_id,
            &page_title,
            upload_code,
            status,
            None,
            None,
        )
        .await;
    }

    let tmp_dir = tmp_dir_for(&state.config.storage_dir);
    if tokio::fs::create_dir_all(&tmp_dir).await.is_err() {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "임시 저장소를 준비할 수 없습니다");
    }

    let mut raw_name: Option<String> = None;
    let mut temp_guard: Option<TempFileGuard> = None;
    let mut total_bytes: u64 = 0;
    let mut sha256_hex_str: Option<String> = None;
    let mut head_sample: Vec<u8> = Vec::with_capacity(SAMPLE_WINDOW_BYTES);
    let mut tail_sample: Vec<u8> = Vec::new();

    while let Ok(Some(mut field)) = multipart.next_field().await {
        if field.name() != Some("file") {
            continue;
        }
        if temp_guard.is_some() {
            return deny_upload_response(
                &state,
                &ctx,
                &session.user,
                page_id,
                &page_title,
                "upload_error",
                StatusCode::BAD_REQUEST,
                None,
                None,
            )
            .await;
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
                        return deny_upload_response(
                            &state,
                            &ctx,
                            &session.user,
                            page_id,
                            &page_title,
                            "too_large",
                            StatusCode::BAD_REQUEST,
                            raw_name.as_deref(),
                            None,
                        )
                        .await;
                    }
                    if head_sample.len() < SAMPLE_WINDOW_BYTES {
                        let need = (SAMPLE_WINDOW_BYTES - head_sample.len()).min(chunk.len());
                        head_sample.extend_from_slice(&chunk[..need]);
                    }
                    if chunk.len() >= SAMPLE_WINDOW_BYTES {
                        tail_sample.clear();
                        tail_sample
                            .extend_from_slice(&chunk[chunk.len() - SAMPLE_WINDOW_BYTES..]);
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
                    return deny_upload_response(
                        &state,
                        &ctx,
                        &session.user,
                        page_id,
                        &page_title,
                        "upload_error",
                        StatusCode::BAD_REQUEST,
                        raw_name.as_deref(),
                        None,
                    )
                    .await;
                }
            }
        }
        if tmp_file.flush().await.is_err() {
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "파일 저장 실패");
        }
        sha256_hex_str = Some(hex::encode(hasher.finalize()));
    }

    let Some(guard) = temp_guard else {
        return deny_upload_response(
            &state,
            &ctx,
            &session.user,
            page_id,
            &page_title,
            "no_file",
            StatusCode::BAD_REQUEST,
            None,
            None,
        )
        .await;
    };
    if total_bytes == 0 {
        return deny_upload_response(
            &state,
            &ctx,
            &session.user,
            page_id,
            &page_title,
            "empty_file",
            StatusCode::BAD_REQUEST,
            raw_name.as_deref(),
            None,
        )
        .await;
    }

    let (clean_name, ext) = match sanitize_original_name(raw_name.as_deref().unwrap_or("")) {
        Ok(pair) => pair,
        Err(err) => {
            let msg = err.public_message();
            let cause = if msg.contains("이중") {
                "double_extension"
            } else {
                "ext_not_allowed"
            };
            return deny_upload_response(
                &state,
                &ctx,
                &session.user,
                page_id,
                &page_title,
                cause,
                StatusCode::BAD_REQUEST,
                raw_name.as_deref(),
                None,
            )
            .await;
        }
    };

    let verified_mime = match verify_magic_and_mime(&ext, &head_sample, &tail_sample) {
        Ok(m) => m,
        Err(err) => {
            let msg = err.public_message();
            let cause = if msg.contains("능동 스크립트") {
                "pdf_active_content"
            } else if msg.contains("HWP") {
                "hwp_not_hwp"
            } else {
                "mime_mismatch"
            };
            return deny_upload_response(
                &state,
                &ctx,
                &session.user,
                page_id,
                &page_title,
                cause,
                StatusCode::BAD_REQUEST,
                Some(&clean_name),
                None,
            )
            .await;
        }
    };

    let tmp_path = guard.disarm();
    if ext == "zip" {
        if let Err(cause) = inspect_zip_attachment(&tmp_path) {
            let _ = tokio::fs::remove_file(&tmp_path).await;
            return deny_upload_response(
                &state,
                &ctx,
                &session.user,
                page_id,
                &page_title,
                cause,
                StatusCode::BAD_REQUEST,
                Some(&clean_name),
                None,
            )
            .await;
        }
    }

    let mut final_size = total_bytes as i64;
    let mut final_sha256 = sha256_hex_str.unwrap_or_default();

    if community_page_is_anon(&auth_row) && matches!(verified_mime, "image/jpeg" | "image/png") {
        let Ok(bytes) = tokio::fs::read(&tmp_path).await else {
            let _ = tokio::fs::remove_file(&tmp_path).await;
            return deny_upload_response(
                &state,
                &ctx,
                &session.user,
                page_id,
                &page_title,
                "image_metadata",
                StatusCode::BAD_REQUEST,
                Some(&clean_name),
                None,
            )
            .await;
        };
        let stripped = if verified_mime == "image/jpeg" {
            strip_jpeg_metadata(&bytes)
        } else {
            strip_png_metadata(&bytes)
        };
        let Some(clean_bytes) = stripped else {
            let _ = tokio::fs::remove_file(&tmp_path).await;
            return deny_upload_response(
                &state,
                &ctx,
                &session.user,
                page_id,
                &page_title,
                "image_metadata",
                StatusCode::BAD_REQUEST,
                Some(&clean_name),
                None,
            )
            .await;
        };
        if clean_bytes.is_empty() {
            let _ = tokio::fs::remove_file(&tmp_path).await;
            return deny_upload_response(
                &state,
                &ctx,
                &session.user,
                page_id,
                &page_title,
                "image_metadata",
                StatusCode::BAD_REQUEST,
                Some(&clean_name),
                None,
            )
            .await;
        }
        if clean_bytes != bytes {
            if tokio::fs::write(&tmp_path, &clean_bytes).await.is_err() {
                let _ = tokio::fs::remove_file(&tmp_path).await;
                return json_err(StatusCode::INTERNAL_SERVER_ERROR, "파일 저장 실패");
            }
            final_size = clean_bytes.len() as i64;
            let mut h = Sha256::new();
            h.update(&clean_bytes);
            final_sha256 = hex::encode(h.finalize());
        }
    }

    // 24h combined quota across `files` + `community.page_attachments` (matching Upload::checkDailyQuota).
    let used_24h: i64 = sqlx::query_scalar(
        "SELECT (SELECT COALESCE(SUM(f.size_bytes), 0) FROM files f \
                  WHERE f.uploaded_by = $1 AND f.created_at > now() - interval '24 hours') \
              + (SELECT COALESCE(SUM(a.size_bytes), 0) FROM community.page_attachments a \
                  WHERE a.uploaded_by = $1 AND a.created_at > now() - interval '24 hours')",
    )
    .bind(session.user.id)
    .fetch_one(pool)
    .await
    .unwrap_or(0);

    if used_24h.saturating_add(final_size) > MAX_DAILY_QUOTA_BYTES {
        let _ = tokio::fs::remove_file(&tmp_path).await;
        return deny_upload_response(
            &state,
            &ctx,
            &session.user,
            page_id,
            &page_title,
            "quota_exceeded",
            StatusCode::BAD_REQUEST,
            Some(&clean_name),
            Some(json!({ "size_bytes": final_size })),
        )
        .await;
    }

    let sensitive_map = scan_file_sensitive(&tmp_path, &ext);
    let sensitive_flags: Vec<String> = sensitive_map.keys().map(|s| (*s).to_string()).collect();
    if !sensitive_flags.is_empty() && is_attachment_wide(&row) {
        let _ = tokio::fs::remove_file(&tmp_path).await;
        return deny_upload_response(
            &state,
            &ctx,
            &session.user,
            page_id,
            &page_title,
            "sensitive_level_required",
            StatusCode::BAD_REQUEST,
            Some(&clean_name),
            Some(json!({ "sensitive": sensitive_map })),
        )
        .await;
    }

    let stored_name = match new_stored_name(&ext) {
        Ok(s) => s,
        Err(_) => {
            let _ = tokio::fs::remove_file(&tmp_path).await;
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
        }
    };
    let scan_status = initial_scan_status();
    let Ok(dest_path) = attachment_dest_path(&state.config.storage_dir, &stored_name) else {
        let _ = tokio::fs::remove_file(&tmp_path).await;
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "저장 경로 오류");
    };

    let mut tx = match pool.begin().await {
        Ok(t) => t,
        Err(_) => {
            let _ = tokio::fs::remove_file(&tmp_path).await;
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
        }
    };

    if sqlx::query("SELECT 1 FROM community.pages WHERE id = $1 FOR NO KEY UPDATE")
        .bind(page_id)
        .execute(&mut *tx)
        .await
        .is_err()
    {
        let _ = tokio::fs::remove_file(&tmp_path).await;
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    let sql_fresh = format!(
        "{} WHERE p.public_id = $2 AND p.deleted_at IS NULL",
        community_page_row_sql(false)
    );
    let fresh = match sqlx::query_as::<_, PageRow>(&sql_fresh)
        .bind(effective_share_viewer_id(&session.user))
        .bind(public_id)
        .fetch_optional(&mut *tx)
        .await
    {
        Ok(Some(f)) if f.id == page_id => f,
        _ => {
            let _ = tx.rollback().await;
            let _ = tokio::fs::remove_file(&tmp_path).await;
            return deny_upload_response(
                &state,
                &ctx,
                &session.user,
                page_id,
                &page_title,
                authz::CODE_NOT_FOUND,
                StatusCode::NOT_FOUND,
                Some(&clean_name),
                None,
            )
            .await;
        }
    };

    let fresh_auth = to_authz_page(&fresh);
    let (still_may, still_code) = authz::decide_attachment_upload(&auth_u, &fresh_auth, &perms);
    if !still_may {
        let _ = tx.rollback().await;
        let _ = tokio::fs::remove_file(&tmp_path).await;
        let status = if authz::decide_page_read(&auth_u, &fresh_auth, &perms).0 {
            StatusCode::FORBIDDEN
        } else {
            StatusCode::NOT_FOUND
        };
        return deny_upload_response(
            &state,
            &ctx,
            &session.user,
            page_id,
            &page_title,
            still_code,
            status,
            Some(&clean_name),
            None,
        )
        .await;
    }
    if !sensitive_flags.is_empty() && is_attachment_wide(&fresh) {
        let _ = tx.rollback().await;
        let _ = tokio::fs::remove_file(&tmp_path).await;
        return deny_upload_response(
            &state,
            &ctx,
            &session.user,
            page_id,
            &page_title,
            "sensitive_level_required",
            StatusCode::BAD_REQUEST,
            Some(&clean_name),
            Some(json!({ "sensitive": sensitive_map })),
        )
        .await;
    }

    #[derive(sqlx::FromRow)]
    struct InsAtt {
        id: i64,
        public_id: Uuid,
    }
    let ins = match sqlx::query_as::<_, InsAtt>(
        "INSERT INTO community.page_attachments \
            (page_id, uploaded_by, original_name, ext, mime, size_bytes, sha256, stored_name, scan_status, sensitive_flags) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10) \
         RETURNING id, public_id",
    )
    .bind(fresh.id)
    .bind(session.user.id)
    .bind(&clean_name)
    .bind(&ext)
    .bind(verified_mime)
    .bind(final_size)
    .bind(&final_sha256)
    .bind(&stored_name)
    .bind(scan_status)
    .bind(&sensitive_flags)
    .fetch_one(&mut *tx)
    .await
    {
        Ok(r) => r,
        Err(_) => {
            let _ = tx.rollback().await;
            let _ = tokio::fs::remove_file(&tmp_path).await;
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "데이터베이스 저장 실패");
        }
    };

    if tokio::fs::rename(&tmp_path, &dest_path).await.is_err() {
        let copied = tokio::fs::copy(&tmp_path, &dest_path).await.is_ok();
        let _ = tokio::fs::remove_file(&tmp_path).await;
        if !copied {
            let _ = tx.rollback().await;
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "파일 이동에 실패했습니다");
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&dest_path, std::fs::Permissions::from_mode(0o640));
    }

    if tx.commit().await.is_err() {
        let _ = tokio::fs::remove_file(&dest_path).await;
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    let mut det = Map::new();
    det.insert("page_id".to_string(), json!(fresh.id));
    det.insert("page_title".to_string(), json!(target_title(&fresh.title)));
    det.insert("granted_by".to_string(), json!(still_code));
    det.insert("ext".to_string(), json!(ext));
    det.insert("mime".to_string(), json!(verified_mime));
    det.insert("size_bytes".to_string(), json!(final_size));
    det.insert("sha256".to_string(), json!(final_sha256));
    det.insert("scan_status".to_string(), json!(scan_status));
    if !sensitive_map.is_empty() {
        det.insert("sensitive".to_string(), json!(sensitive_map));
    }
    let det_val = Value::Object(community_anon_audit_detail(&fresh_auth, det));

    audit_community(
        &state,
        &ctx,
        Some(&session.user),
        "attachment.upload",
        Some("page_attachment"),
        Some(ins.id),
        Some(&clean_name),
        "allow",
        None,
        Some(&det_val),
        "문서 첨부 파일 업로드",
    )
    .await;

    (
        StatusCode::CREATED,
        Json(json!({
            "id": ins.public_id.to_string(),
            "name": clean_name,
            "size": final_size,
            "image": is_attachment_image_mime(verified_mime),
            "scan_status": scan_status,
        })),
    )
        .into_response()
}

// ─────────────────────────────────────────────────────────────────────────────
// 2. attachments_list (GET /api/pages/{id}/attachments)
// ─────────────────────────────────────────────────────────────────────────────

/// Lists attachment metadata map for a readable page (`GET /api/pages/{id}/attachments`).
pub async fn attachments_list(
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
        "GET /api/pages/{id}/attachments",
        false,
        false,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let Some(public_id) = parse_uuid_str(&id_str) else {
        return json_err(StatusCode::NOT_FOUND, authz::MSG_NOT_FOUND);
    };

    let pool = state.db.pool();
    let row = match community_page_row(pool, public_id, &session.user).await {
        Ok(Some(r)) => r,
        Ok(None) => return json_err(StatusCode::NOT_FOUND, authz::MSG_NOT_FOUND),
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };
    let perms = match load_user_permissions(pool, &session.user.role).await {
        Ok(p) => p,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let auth_u = AuthUser::from(&session.user);
    let auth_row = to_authz_page(&row);
    let (may_read, code) = authz::decide_attachment_read(&auth_u, &auth_row, row.id, &perms);
    if !may_read {
        tracing::warn!(request_id = %ctx.request_id, code, "community attachments-list deny");
        return json_err(StatusCode::NOT_FOUND, authz::MSG_NOT_FOUND);
    }

    #[derive(sqlx::FromRow)]
    struct AttTitleRow {
        public_id: Uuid,
        original_name: String,
        size_bytes: i64,
        mime: String,
        scan_status: String,
    }
    let rows = match sqlx::query_as::<_, AttTitleRow>(
        "SELECT a.public_id, a.original_name, a.size_bytes, a.mime, a.scan_status \
           FROM community.page_attachments a \
          WHERE a.page_id = $1 \
          ORDER BY a.created_at, a.id \
          LIMIT $2",
    )
    .bind(row.id)
    .bind(ATTACHMENT_TITLES_MAX)
    .fetch_all(pool)
    .await
    {
        Ok(r) => r,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let mut map: HashMap<String, Value> = HashMap::with_capacity(rows.len());
    for a in rows {
        map.insert(
            a.public_id.to_string(),
            json!({
                "name": a.original_name,
                "size": a.size_bytes,
                "image": is_attachment_image_mime(&a.mime),
                "scan_status": a.scan_status,
            }),
        );
    }

    (
        StatusCode::OK,
        Json(json!({ "attachment_titles": map })),
    )
        .into_response()
}

// ─────────────────────────────────────────────────────────────────────────────
// 3-4. attachments_raw & attachments_download
// ─────────────────────────────────────────────────────────────────────────────

#[derive(Debug, sqlx::FromRow)]
struct FullAttachmentRow {
    id: i64,
    page_id: i64,
    original_name: String,
    mime: String,
    size_bytes: i64,
    sha256: String,
    stored_name: String,
    scan_status: String,
    exec_content: bool,
}

async fn deny_attachment_download_response(
    state: &CommunityState,
    ctx: &RequestContext,
    actor: &moa_db::models::UserRow,
    page_id: i64,
    page_title: &str,
    part: &str,
    cause: &str,
    status: StatusCode,
    att_ref: Option<&FullAttachmentRow>,
) -> Response {
    let det = json!({
        "page_title": page_title,
        "page_id": page_id,
        "part": part,
        "cause": cause,
    });
    audit_community(
        state,
        ctx,
        Some(actor),
        "attachment.download",
        Some("page_attachment"),
        att_ref.map(|a| a.id),
        att_ref.map(|a| a.original_name.as_str()),
        "deny",
        Some("refused"),
        Some(&det),
        "문서 첨부 파일 열람 거부",
    )
    .await;
    match status {
        StatusCode::LOCKED => (
            StatusCode::LOCKED,
            [(RETRY_AFTER, "5")],
            Json(json!({ "error": "보안 검사 중입니다. 잠시 후 다시 시도해 주세요." })),
        )
            .into_response(),
        StatusCode::INTERNAL_SERVER_ERROR => {
            json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류")
        }
        StatusCode::NOT_FOUND => json_err(StatusCode::NOT_FOUND, authz::MSG_NOT_FOUND),
        _ => {
            let msg = if cause == "scan_infected" {
                "바이러스 등 위험한 파일로 판정되어 내려받을 수 없습니다"
            } else {
                authz::MSG_FORBIDDEN
            };
            json_err(StatusCode::FORBIDDEN, msg)
        }
    }
}

async fn run_attachment_gate(
    state: &CommunityState,
    ctx: &RequestContext,
    actor: &moa_db::models::UserRow,
    page_uuid: Uuid,
    att_uuid: Uuid,
    part: &'static str,
) -> Result<(FullAttachmentRow, PathBuf), Response> {
    let pool = state.db.pool();
    let row = match community_page_row(pool, page_uuid, actor).await {
        Ok(Some(r)) => r,
        Ok(None) => return Err(json_err(StatusCode::NOT_FOUND, authz::MSG_NOT_FOUND)),
        Err(_) => return Err(json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류")),
    };
    let perms = match load_user_permissions(pool, &actor.role).await {
        Ok(p) => p,
        Err(_) => return Err(json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류")),
    };

    let page_id = row.id;
    let page_title = target_title(&row.title);

    let att = match sqlx::query_as::<_, FullAttachmentRow>(
        "SELECT a.id, a.page_id, a.original_name, a.mime, a.size_bytes, \
                a.sha256, a.stored_name, a.scan_status, a.exec_content \
           FROM community.page_attachments a \
          WHERE a.page_id = $1 AND a.public_id = $2",
    )
    .bind(page_id)
    .bind(att_uuid)
    .fetch_optional(pool)
    .await
    {
        Ok(a) => a,
        Err(_) => return Err(json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류")),
    };

    let Some(att_row) = att else {
        return Err(deny_attachment_download_response(
            state,
            ctx,
            actor,
            page_id,
            &page_title,
            part,
            authz::CODE_NOT_FOUND,
            StatusCode::NOT_FOUND,
            None,
        )
        .await);
    };

    let auth_u = AuthUser::from(actor);
    let auth_page = to_authz_page(&row);
    let (may_read, read_code) =
        authz::decide_attachment_read(&auth_u, &auth_page, att_row.page_id, &perms);
    if !may_read {
        return Err(deny_attachment_download_response(
            state,
            ctx,
            actor,
            page_id,
            &page_title,
            part,
            read_code,
            StatusCode::NOT_FOUND,
            Some(&att_row),
        )
        .await);
    }

    if part == "raw" && !is_attachment_image_mime(&att_row.mime) {
        return Err(deny_attachment_download_response(
            state,
            ctx,
            actor,
            page_id,
            &page_title,
            part,
            "not_image",
            StatusCode::NOT_FOUND,
            Some(&att_row),
        )
        .await);
    }
    if att_row.exec_content {
        return Err(deny_attachment_download_response(
            state,
            ctx,
            actor,
            page_id,
            &page_title,
            part,
            "exec_content",
            StatusCode::FORBIDDEN,
            Some(&att_row),
        )
        .await);
    }
    if att_row.scan_status != "clean" {
        if att_row.scan_status == "infected" {
            return Err(deny_attachment_download_response(
                state,
                ctx,
                actor,
                page_id,
                &page_title,
                part,
                "scan_infected",
                StatusCode::FORBIDDEN,
                Some(&att_row),
            )
            .await);
        }
        return Err(deny_attachment_download_response(
            state,
            ctx,
            actor,
            page_id,
            &page_title,
            part,
            "scan_pending",
            StatusCode::LOCKED,
            Some(&att_row),
        )
        .await);
    }

    let Ok(disk_path) = attachment_read_path(&state.config.storage_dir, &att_row.stored_name)
    else {
        tracing::error!(att_id = att_row.id, "attachment bytes missing");
        return Err(deny_attachment_download_response(
            state,
            ctx,
            actor,
            page_id,
            &page_title,
            part,
            "file_missing",
            StatusCode::INTERNAL_SERVER_ERROR,
            Some(&att_row),
        )
        .await);
    };

    match verify_file_sha256(&disk_path, &att_row.sha256).await {
        Ok(true) => {}
        Ok(false) => {
            tracing::error!(att_id = att_row.id, "attachment hash mismatch");
            return Err(deny_attachment_download_response(
                state,
                ctx,
                actor,
                page_id,
                &page_title,
                part,
                "hash_mismatch",
                StatusCode::INTERNAL_SERVER_ERROR,
                Some(&att_row),
            )
            .await);
        }
        Err(_) => {
            tracing::error!(att_id = att_row.id, "attachment bytes unreadable");
            return Err(deny_attachment_download_response(
                state,
                ctx,
                actor,
                page_id,
                &page_title,
                part,
                "file_missing",
                StatusCode::INTERNAL_SERVER_ERROR,
                Some(&att_row),
            )
            .await);
        }
    }

    let det = json!({
        "granted_by": read_code,
        "page_title": page_title,
        "page_id": page_id,
        "part": part,
        "size_bytes": att_row.size_bytes,
        "sha256": att_row.sha256,
    });
    audit_community(
        state,
        ctx,
        Some(actor),
        "attachment.download",
        Some("page_attachment"),
        Some(att_row.id),
        Some(&att_row.original_name),
        "allow",
        Some(read_code),
        Some(&det),
        "문서 첨부 파일 열람",
    )
    .await;

    Ok((att_row, disk_path))
}

/// Streams an inline sandboxed image attachment (`GET /api/pages/{id}/attachments/{gid}/raw`).
pub async fn attachments_raw(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath((page_id_str, att_id_str)): AxumPath<(String, String)>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.read",
        "GET /api/pages/{id}/attachments/{gid}/raw",
        false,
        false,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let (Some(page_uuid), Some(att_uuid)) =
        (parse_uuid_str(&page_id_str), parse_uuid_str(&att_id_str))
    else {
        return json_err(StatusCode::NOT_FOUND, authz::MSG_NOT_FOUND);
    };

    let (att, path) = match run_attachment_gate(
        &state,
        &ctx,
        &session.user,
        page_uuid,
        att_uuid,
        "raw",
    )
    .await
    {
        Ok(r) => r,
        Err(resp) => return resp,
    };

    if !is_attachment_image_mime(&att.mime) {
        return json_err(StatusCode::NOT_FOUND, authz::MSG_NOT_FOUND);
    }

    let Ok(bytes) = tokio::fs::read(&path).await else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    };
    let len = bytes.len();
    let mut res = Response::new(Body::from(bytes));
    *res.status_mut() = StatusCode::OK;
    let h = res.headers_mut();
    h.insert(
        CONTENT_TYPE,
        HeaderValue::from_str(&att.mime).unwrap_or_else(|_| HeaderValue::from_static("image/png")),
    );
    h.insert(
        CONTENT_LENGTH,
        HeaderValue::from_str(&len.to_string()).unwrap_or_else(|_| HeaderValue::from_static("0")),
    );
    if let Ok(val) = HeaderValue::from_str(&build_disposition("inline", &att.original_name)) {
        h.insert(CONTENT_DISPOSITION, val);
    }
    h.insert(
        CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("sandbox; default-src 'none'; frame-ancestors 'self'"),
    );
    h.insert(X_FRAME_OPTIONS, HeaderValue::from_static("SAMEORIGIN"));
    h.insert(X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    h.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert(REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    res
}

/// Downloads a page attachment as `application/octet-stream` (`GET /api/pages/{id}/attachments/{gid}/download`).
pub async fn attachments_download(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath((page_id_str, att_id_str)): AxumPath<(String, String)>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.read",
        "GET /api/pages/{id}/attachments/{gid}/download",
        false,
        false,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let (Some(page_uuid), Some(att_uuid)) =
        (parse_uuid_str(&page_id_str), parse_uuid_str(&att_id_str))
    else {
        return json_err(StatusCode::NOT_FOUND, authz::MSG_NOT_FOUND);
    };

    let (att, path) = match run_attachment_gate(
        &state,
        &ctx,
        &session.user,
        page_uuid,
        att_uuid,
        "download",
    )
    .await
    {
        Ok(r) => r,
        Err(resp) => return resp,
    };

    let Ok(bytes) = tokio::fs::read(&path).await else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    };
    let len = bytes.len();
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
    if let Ok(val) = HeaderValue::from_str(&build_disposition("attachment", &att.original_name)) {
        h.insert(CONTENT_DISPOSITION, val);
    }
    h.insert(X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    h.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    res
}

/// Resolved community page attachment readable by an authenticated caller for document review import.
pub struct ReviewAttachmentSource {
    pub page_id: i64,
    pub attachment_id: i64,
    pub original_name: String,
    pub mime: String,
    pub size_bytes: i64,
    pub sha256: String,
    pub disk_path: PathBuf,
}

/// Validates that `actor` can read and import `att_uuid` attached to community `page_uuid`.
pub async fn resolve_readable_attachment_for_review(
    state: &CommunityState,
    ctx: &RequestContext,
    actor: &moa_db::models::UserRow,
    page_uuid: Uuid,
    att_uuid: Uuid,
) -> Result<ReviewAttachmentSource, Response> {
    let (att, disk_path) =
        run_attachment_gate(state, ctx, actor, page_uuid, att_uuid, "review_import").await?;
    Ok(ReviewAttachmentSource {
        page_id: att.page_id,
        attachment_id: att.id,
        original_name: att.original_name,
        mime: att.mime,
        size_bytes: att.size_bytes,
        sha256: att.sha256,
        disk_path,
    })
}

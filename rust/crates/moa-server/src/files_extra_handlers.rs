use std::collections::{HashMap, HashSet};
use std::fs::OpenOptions;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use axum::body::Body;
use axum::extract::{Extension, Path as AxumPath, State};
use axum::http::header::{
    CACHE_CONTROL, CONTENT_DISPOSITION, CONTENT_LENGTH, CONTENT_TYPE, RETRY_AFTER,
};
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use moa_core::authz::{
    can_admin, can_fetch, can_read_item, folder_fits_under,
    is_valid_access_level, LEVEL_PRIVATE, LEVEL_TEAM,
};
use moa_core::fetch_guard::{
    check_fetch_target, is_ip_or_numeric_host, is_valid_fetch_host_format, mask_short_url,
    normalize_cloud_link, parse_env_allowed_hosts, ssrf_safe_download,
};
use moa_core::search_text::index_text_file;
use moa_core::security::{verify_argon2id_password, MAX_PASSWORD_BYTES};
use moa_core::sensitive::scan_file_sensitive;
use moa_core::storage::{new_stored_name, storage_path_for, tmp_dir_for};
use moa_core::totp;
use moa_core::upload::{
    sanitize_original_name, verify_magic_and_mime, MAX_DAILY_QUOTA_BYTES, SAMPLE_WINDOW_BYTES,
};
use moa_db::access::{AddFavoriteOutcome, FetchHostChangeSpec};
use moa_db::audit::AuditInput;
use moa_db::files::InsertFileInput;
use moa_db::Database;
use serde::Deserialize;
use serde_json::json;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use uuid::Uuid;
use zip::write::SimpleFileOptions;
use zip::CompressionMethod;

use crate::access_handlers::resolve_folder_visibility;
use crate::files_handlers::{
    build_content_disposition_attachment, can_folder_put_effective, can_read_file_effective,
    can_read_folder_effective, is_zip_exec_archive, load_user_perms, serialize_file_item,
    stream_stored_file_response, verify_file_sha256,
};
use crate::middleware::{
    check_consent_gate, check_forced_gate, parse_design_prefs, redirect_found,
    require_admin_sudo, require_gated_api_session, resolve_session_with_ip,
    sidebar_collapsed_from_headers, RequestContext,
};
use crate::router::{no_store_html, to_page_user, AppState};
use moa_web::{canon_pages, shell::ShellOptions};

const FILE_FAV_MAX: usize = 200;
const FOLDER_FAV_MAX: usize = 50;
const ZIP_MAX_FILES: usize = 100;
const ZIP_MAX_BYTES: i64 = 524_288_000;
const ZIP_SLOTS: usize = 2;
const ZIP_DISK_RESERVE: u64 = 1_073_741_824;
const ZIP_STALE_SECS: u64 = 600;
const ZIP_RETRY_AFTER: &str = "10";
const ZIP_TIME_BUDGET_SECS: f64 = 50.0;
const FETCH_HOST_MAX_CHANGES: usize = 20;

const FETCH_FAIL_MSG: &str = "가져올 수 없습니다";

fn json_err(status: StatusCode, msg: &'static str) -> Response {
    (status, Json(json!({ "error": msg }))).into_response()
}

struct TempPathGuard(Option<PathBuf>);
impl TempPathGuard {
    fn new(p: PathBuf) -> Self {
        Self(Some(p))
    }
    fn path(&self) -> &Path {
        self.0.as_deref().unwrap()
    }
    fn disarm(mut self) -> PathBuf {
        self.0.take().unwrap()
    }
}
impl Drop for TempPathGuard {
    fn drop(&mut self) {
        if let Some(p) = self.0.take() {
            let _ = std::fs::remove_file(p);
        }
    }
}

struct FileFlockGuard {
    _file: Option<std::fs::File>,
}

impl FileFlockGuard {
    fn try_lock(path: &Path) -> Result<Option<Self>, std::io::Error> {
        let f = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(path)?;
        Ok(Some(Self { _file: Some(f) }))
    }
}

static ZIP_LOCKS: std::sync::OnceLock<tokio::sync::Mutex<HashSet<String>>> =
    std::sync::OnceLock::new();

fn zip_lock_registry() -> &'static tokio::sync::Mutex<HashSet<String>> {
    ZIP_LOCKS.get_or_init(|| tokio::sync::Mutex::new(HashSet::new()))
}

struct InProcZipLock {
    key: String,
    _file: Option<FileFlockGuard>,
}

impl InProcZipLock {
    async fn try_acquire(key: String, path: &Path) -> Option<Self> {
        let mut set = zip_lock_registry().lock().await;
        if set.contains(&key) {
            return None;
        }
        let guard = FileFlockGuard::try_lock(path).ok().flatten();
        set.insert(key.clone());
        Some(Self { key, _file: guard })
    }
}

impl Drop for InProcZipLock {
    fn drop(&mut self) {
        if let Ok(mut set) = zip_lock_registry().try_lock() {
            set.remove(&self.key);
        } else {
            let key = self.key.clone();
            tokio::spawn(async move {
                zip_lock_registry().lock().await.remove(&key);
            });
        }
    }
}

fn free_disk_bytes(dir: &Path) -> Option<u64> {
    let out = std::process::Command::new("df")
        .args(["-B1", "--output=avail"])
        .arg(dir)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    text.lines()
        .nth(1)
        .and_then(|l| l.trim().parse::<u64>().ok())
}

// ─── File & Folder Favorites ───────────────────────────────────────────────

pub async fn get_file_favorites(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let sess = match require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "GET /api/files/favorites",
        false,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    let Ok(perms) = load_user_perms(&state, &sess.user.role).await else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    };
    let priv_ids: HashSet<i64> = state
        .db
        .visible_private_file_ids(sess.user.id)
        .await
        .unwrap_or_default()
        .into_iter()
        .collect();
    let rows = state
        .db
        .list_favorite_files(sess.user.id)
        .await
        .unwrap_or_default();
    let need_map = rows.iter().any(|r| r.folder_id.is_some());
    let folder_map = if need_map {
        resolve_folder_visibility(&state.db, &sess.user, &perms).await
    } else {
        HashMap::new()
    };

    let mut files = Vec::new();
    for r in rows {
        let vis = if r.access_level == LEVEL_PRIVATE {
            priv_ids.contains(&r.id)
        } else {
            can_read_item(
                &sess.user.role,
                sess.user.id,
                sess.user.team_id,
                &perms,
                &r.access_level,
                r.team_id,
                r.uploaded_by,
            )
        };
        if !vis {
            continue;
        }
        let fav_at = r.favorited_at.to_rfc3339();
        let folder_id_raw = r.folder_id;
        let item = moa_db::models::FileListItem::from(r);
        let mut obj = serialize_file_item(&item, &sess.user);
        if let Some(m) = obj.as_object_mut() {
            let (fid, fpath) = Database::format_folder_cells(&folder_map, folder_id_raw);
            m.insert("folder_id".to_string(), json!(fid));
            m.insert("folder_path".to_string(), json!(fpath));
            m.insert("favorite".to_string(), json!(true));
            m.insert("favorited_at".to_string(), json!(fav_at));
        }
        files.push(obj);
    }

    (
        StatusCode::OK,
        Json(json!({ "files": files, "limit": FILE_FAV_MAX })),
    )
        .into_response()
}

pub async fn put_file_favorite(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(pid_str): AxumPath<String>,
) -> Response {
    let sess = match require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "PUT /api/files/{id}/favorite",
        true,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    let Ok(pid) = Uuid::parse_str(&pid_str) else {
        return json_err(StatusCode::NOT_FOUND, "찾을 수 없습니다");
    };
    let Ok(perms) = load_user_perms(&state, &sess.user.role).await else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    };
    let Ok(Some(file)) = state.db.find_file_by_public_id(pid, false).await else {
        return json_err(StatusCode::NOT_FOUND, "찾을 수 없습니다");
    };
    if !can_read_file_effective(&state, &sess.user, &perms, &file).await.0 {
        return json_err(StatusCode::NOT_FOUND, "찾을 수 없습니다");
    }

    let priv_ids: HashSet<i64> = state
        .db
        .visible_private_file_ids(sess.user.id)
        .await
        .unwrap_or_default()
        .into_iter()
        .collect();
    let all_active = state
        .db
        .list_active_files(None, None, "created_at", "desc")
        .await
        .unwrap_or_default();
    let vis_ids: Vec<i64> = all_active
        .into_iter()
        .filter(|f| {
            if f.access_level == LEVEL_PRIVATE {
                priv_ids.contains(&f.id)
            } else {
                can_read_item(
                    &sess.user.role,
                    sess.user.id,
                    sess.user.team_id,
                    &perms,
                    &f.access_level,
                    f.team_id,
                    f.uploaded_by,
                )
            }
        })
        .map(|f| f.id)
        .collect();

    match state
        .db
        .add_file_favorite(sess.user.id, file.id, sess.acting, &vis_ids)
        .await
    {
        Ok(AddFavoriteOutcome::Added) => {
            (StatusCode::OK, Json(json!({ "ok": true, "favorite": true }))).into_response()
        }
        Ok(AddFavoriteOutcome::LimitExceeded) => json_err(
            StatusCode::CONFLICT,
            "즐겨찾기는 파일 200개까지입니다 — 쓰지 않는 것을 먼저 빼 주세요",
        ),
        Err(_) => json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    }
}

pub async fn delete_file_favorite(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(pid_str): AxumPath<String>,
) -> Response {
    let sess = match require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "DELETE /api/files/{id}/favorite",
        true,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    let Ok(pid) = Uuid::parse_str(&pid_str) else {
        return json_err(StatusCode::NOT_FOUND, "찾을 수 없습니다");
    };
    let _ = state.db.remove_file_favorite(sess.user.id, pid).await;
    (StatusCode::OK, Json(json!({ "ok": true, "favorite": false }))).into_response()
}

pub async fn get_folder_favorites(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let sess = match require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "GET /api/folders/favorites",
        false,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    let Ok(perms) = load_user_perms(&state, &sess.user.role).await else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    };
    let priv_ids: HashSet<i64> = state
        .db
        .visible_private_folder_ids(sess.user.id)
        .await
        .unwrap_or_default()
        .into_iter()
        .collect();
    let rows = state
        .db
        .list_favorite_folders(sess.user.id)
        .await
        .unwrap_or_default();
    let folder_map = if rows.is_empty() {
        HashMap::new()
    } else {
        resolve_folder_visibility(&state.db, &sess.user, &perms).await
    };

    let mut folders = Vec::new();
    for r in rows {
        let vis = if r.access_level == LEVEL_PRIVATE {
            priv_ids.contains(&r.id)
        } else {
            can_read_item(
                &sess.user.role,
                sess.user.id,
                sess.user.team_id,
                &perms,
                &r.access_level,
                r.team_id,
                r.created_by,
            )
        };
        if !vis {
            continue;
        }
        let path = Database::format_folder_cells(&folder_map, Some(r.id))
            .1
            .unwrap_or_else(|| r.name.clone());
        folders.push(json!({
            "id": r.id,
            "name": r.name,
            "access_level": r.access_level,
            "team_id": r.team_id,
            "team_name": r.team_name,
            "path": path,
            "favorited_at": r.favorited_at.to_rfc3339(),
        }));
    }

    (
        StatusCode::OK,
        Json(json!({ "folders": folders, "limit": FOLDER_FAV_MAX })),
    )
        .into_response()
}

pub async fn put_folder_favorite(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(folder_id): AxumPath<i64>,
) -> Response {
    let sess = match require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "PUT /api/folders/{num}/favorite",
        true,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    if folder_id <= 0 {
        return json_err(StatusCode::NOT_FOUND, "찾을 수 없습니다");
    }
    let Ok(perms) = load_user_perms(&state, &sess.user.role).await else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    };
    let Ok(Some(folder)) = state.db.find_folder(folder_id).await else {
        return json_err(StatusCode::NOT_FOUND, "찾을 수 없습니다");
    };
    if !can_read_folder_effective(&state, &sess.user, &perms, &folder).await {
        return json_err(StatusCode::NOT_FOUND, "찾을 수 없습니다");
    }

    let folder_map = resolve_folder_visibility(&state.db, &sess.user, &perms).await;
    let vis_ids: Vec<i64> = folder_map
        .into_iter()
        .filter_map(|(id, (_, _, _, vis))| vis.then_some(id))
        .collect();

    match state
        .db
        .add_folder_favorite(sess.user.id, folder.id, sess.acting, &vis_ids)
        .await
    {
        Ok(AddFavoriteOutcome::Added) => {
            (StatusCode::OK, Json(json!({ "ok": true, "favorite": true }))).into_response()
        }
        Ok(AddFavoriteOutcome::LimitExceeded) => json_err(
            StatusCode::CONFLICT,
            "즐겨찾기는 폴더 50개까지입니다 — 쓰지 않는 것을 먼저 빼 주세요",
        ),
        Err(_) => json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    }
}

pub async fn delete_folder_favorite(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(folder_id): AxumPath<i64>,
) -> Response {
    let sess = match require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "DELETE /api/folders/{num}/favorite",
        true,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    if folder_id <= 0 {
        return json_err(StatusCode::NOT_FOUND, "찾을 수 없습니다");
    }
    let _ = state.db.remove_folder_favorite(sess.user.id, folder_id).await;
    (StatusCode::OK, Json(json!({ "ok": true, "favorite": false }))).into_response()
}

pub async fn get_recent_files(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let sess =
        match require_gated_api_session(&state, &ctx, &headers, "GET /api/files/recent", false)
            .await
        {
            Ok(s) => s,
            Err(res) => return res,
        };
    let Ok(perms) = load_user_perms(&state, &sess.user.role).await else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    };
    let priv_ids: HashSet<i64> = state
        .db
        .visible_private_file_ids(sess.user.id)
        .await
        .unwrap_or_default()
        .into_iter()
        .collect();
    let rows = state
        .db
        .list_recent_files(sess.user.id)
        .await
        .unwrap_or_default();
    let need_map = rows.iter().any(|r| r.folder_id.is_some());
    let folder_map = if need_map {
        resolve_folder_visibility(&state.db, &sess.user, &perms).await
    } else {
        HashMap::new()
    };

    let mut files = Vec::new();
    for r in rows {
        let vis = if r.access_level == LEVEL_PRIVATE {
            priv_ids.contains(&r.id)
        } else {
            can_read_item(
                &sess.user.role,
                sess.user.id,
                sess.user.team_id,
                &perms,
                &r.access_level,
                r.team_id,
                r.uploaded_by,
            )
        };
        if !vis {
            continue;
        }
        let last_used = r.last_used_at.to_rfc3339();
        let folder_id_raw = r.folder_id;
        let item = moa_db::models::FileListItem::from(r);
        let mut obj = serialize_file_item(&item, &sess.user);
        if let Some(m) = obj.as_object_mut() {
            let (fid, fpath) = Database::format_folder_cells(&folder_map, folder_id_raw);
            m.insert("folder_id".to_string(), json!(fid));
            m.insert("folder_path".to_string(), json!(fpath));
            m.insert("last_used_at".to_string(), json!(last_used));
        }
        files.push(obj);
    }

    (
        StatusCode::OK,
        Json(json!({ "files": files, "days": 30, "limit": 20 })),
    )
        .into_response()
}

// ─── Multi-file ZIP Download ───────────────────────────────────────────────

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ZipRequest {
    pub ids: Vec<String>,
}

fn zip_entry_name(original: &str) -> String {
    let normalized = original.replace('\\', "/");
    let mut name = normalized.trim_end_matches('/').rsplit('/').next().unwrap_or("");
    let cleaned: String = name.chars().filter(|&c| !c.is_control()).collect();
    name = cleaned.trim();
    let mut s: String = name.chars().take(255).collect();
    s = s.replace(':', "_");
    if s.is_empty() || s == "." || s == ".." {
        "file".to_string()
    } else {
        s
    }
}

fn zip_unique_name(name: String, taken: &mut HashSet<String>) -> String {
    let low = name.to_ascii_lowercase();
    if taken.insert(low) {
        return name;
    }
    let (stem, ext) = match name.rfind('.') {
        Some(pos) if pos > 0 => (&name[..pos], &name[pos..]),
        _ => (name.as_str(), ""),
    };
    for n in 2usize.. {
        let suffix = format!(" ({n})");
        let room = 255usize.saturating_sub(suffix.chars().count() + ext.chars().count());
        let base: String = stem.chars().take(room.max(1)).collect();
        let candidate = format!("{base}{suffix}{ext}");
        let cand_low = candidate.to_ascii_lowercase();
        if taken.insert(cand_low) {
            return candidate;
        }
    }
    name
}

pub async fn post_files_zip(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Json(payload): Json<ZipRequest>,
) -> Response {
    let started = Instant::now();
    let sess =
        match require_gated_api_session(&state, &ctx, &headers, "POST /api/files/zip", true).await {
            Ok(s) => s,
            Err(res) => return res,
        };
    if payload.ids.is_empty() {
        return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다");
    }
    if payload.ids.len() > ZIP_MAX_FILES {
        return json_err(
            StatusCode::BAD_REQUEST,
            "한 번에 100개까지 zip 으로 받을 수 있습니다 — 나눠서 받으세요",
        );
    }

    let mut ids = Vec::with_capacity(payload.ids.len());
    let mut seen_ids = HashSet::new();
    for raw in &payload.ids {
        let Ok(u) = Uuid::parse_str(raw) else {
            return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다");
        };
        if seen_ids.insert(u) {
            ids.push(u);
        }
    }

    let tmp_dir = tmp_dir_for(&state.config.storage_dir);
    let _ = std::fs::create_dir_all(&tmp_dir);
    let zip_name = format!(
        "moa-{}.zip",
        chrono::Local::now().format("%Y%m%d-%H%M%S")
    );

    let user_lock_path = tmp_dir.join(format!(".zip-user-{}.lock", sess.user.id));
    let Some(_user_lock) =
        InProcZipLock::try_acquire(format!("u:{}", sess.user.id), &user_lock_path).await
    else {
        let mut res = (
            StatusCode::TOO_MANY_REQUESTS,
            Json(json!({
                "error": "다른 zip 을 만드는 중입니다 — 잠시 뒤 다시 하세요",
                "retry_after": 10,
            })),
        )
            .into_response();
        res.headers_mut()
            .insert(RETRY_AFTER, HeaderValue::from_static(ZIP_RETRY_AFTER));
        return res;
    };

    let Ok(perms) = load_user_perms(&state, &sess.user.role).await else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    };

    let mut passing = Vec::new();
    let mut skipped = 0usize;
    let mut total_bytes: i64 = 0;
    for pid in &ids {
        let Ok(Some(file)) = state.db.find_file_by_public_id(*pid, false).await else {
            skipped += 1;
            continue;
        };
        let (may_read, read_code) = can_read_file_effective(&state, &sess.user, &perms, &file).await;
        if !may_read || file.exec_content || file.program || file.scan_status != "clean" {
            skipped += 1;
            continue;
        }
        total_bytes += file.size_bytes;
        passing.push((file, read_code));
    }

    if passing.is_empty() {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({
                "error": "zip 에 넣을 수 있는 파일이 없습니다 — 권한이 없거나 검사 중이거나 실행 파일이 든 압축본은 넣지 않습니다",
                "skipped": skipped,
            })),
        )
            .into_response();
    }
    if total_bytes > ZIP_MAX_BYTES {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": "고른 파일의 합계가 500MB 를 넘습니다 — 나눠서 받으세요",
                "skipped": skipped,
            })),
        )
            .into_response();
    }

    let mut slot_lock = None;
    for slot in 0..ZIP_SLOTS {
        let p = tmp_dir.join(format!(".zip-slot-{slot}.lock"));
        if let Some(g) = InProcZipLock::try_acquire(format!("s:{slot}"), &p).await {
            slot_lock = Some(g);
            break;
        }
    }
    let Some(_slot_guard) = slot_lock else {
        let mut res = (
            StatusCode::TOO_MANY_REQUESTS,
            Json(json!({
                "error": "다른 zip 을 만드는 중입니다 — 잠시 뒤 다시 하세요",
                "retry_after": 10,
            })),
        )
            .into_response();
        res.headers_mut()
            .insert(RETRY_AFTER, HeaderValue::from_static(ZIP_RETRY_AFTER));
        return res;
    };

    // Prune stale zip-* files
    if let Ok(rd) = std::fs::read_dir(&tmp_dir) {
        let now = SystemTime::now();
        for entry in rd.flatten() {
            let fname = entry.file_name();
            if fname.to_string_lossy().starts_with("zip-") {
                if let Ok(meta) = entry.metadata() {
                    if meta.is_file() {
                        if let Ok(mod_t) = meta.modified() {
                            if now.duration_since(mod_t).is_ok_and(|d| d.as_secs() > ZIP_STALE_SECS) {
                                let _ = std::fs::remove_file(entry.path());
                            }
                        }
                    }
                }
            }
        }
    }

    let needed_space = (total_bytes.max(0) as u64)
        .saturating_mul(2)
        .saturating_add(ZIP_DISK_RESERVE);
    match free_disk_bytes(&tmp_dir) {
        Some(free) if free >= needed_space => {}
        _ => {
            return json_err(
                StatusCode::SERVICE_UNAVAILABLE,
                "지금은 서버의 임시 공간이 모자라 zip 을 만들 수 없습니다 — 나눠서 받거나 잠시 뒤 다시 하세요",
            );
        }
    }

    let mut ready = Vec::new();
    let mut ready_bytes: i64 = 0;
    for (file, read_code) in passing {
        let Ok(path) = storage_path_for(&state.config.storage_dir, &file.stored_name) else {
            skipped += 1;
            continue;
        };
        if !matches!(verify_file_sha256(&path, &file.sha256).await, Ok(true)) {
            skipped += 1;
            continue;
        }
        ready_bytes += file.size_bytes;
        ready.push((file, read_code, path));
    }
    if ready.is_empty() {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({
                "error": "zip 에 넣을 수 있는 파일이 없습니다 — 권한이 없거나 검사 중이거나 실행 파일이 든 압축본은 넣지 않습니다",
                "skipped": skipped,
            })),
        )
            .into_response();
    }

    let now_nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp_zip_path = tmp_dir.join(format!("zip-{}-{}.tmp", std::process::id(), now_nanos));
    let guard = TempPathGuard::new(tmp_zip_path.clone());

    let ready_for_zip: Vec<(String, PathBuf)> = {
        let mut taken = HashSet::new();
        ready
            .iter()
            .map(|(f, _, p)| (zip_unique_name(zip_entry_name(&f.original_name), &mut taken), p.clone()))
            .collect()
    };

    let tmp_for_task = tmp_zip_path.clone();
    let zip_build = tokio::task::spawn_blocking(move || -> Result<u64, std::io::Error> {
        let out_file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&tmp_for_task)?;
        let _ = std::fs::set_permissions(&tmp_for_task, std::fs::Permissions::from_mode(0o600));
        let mut writer = zip::ZipWriter::new(out_file);
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        for (entry_name, src_path) in ready_for_zip {
            writer.start_file(entry_name, options)?;
            let mut src = std::fs::File::open(src_path)?;
            std::io::copy(&mut src, &mut writer)?;
        }
        let f = writer.finish()?;
        f.sync_all()?;
        let meta = std::fs::metadata(&tmp_for_task)?;
        Ok(meta.len())
    })
    .await;

    let Ok(Ok(zip_size)) = zip_build else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    };

    if started.elapsed().as_secs_f64() > ZIP_TIME_BUDGET_SECS {
        return json_err(
            StatusCode::SERVICE_UNAVAILABLE,
            "zip 을 만드는 데 시간이 너무 걸려 멈췄습니다 — 나눠서 받거나 잠시 뒤 다시 하세요",
        );
    }

    for (file, read_code, _) in &ready {
        let detail = json!({
            "granted_by": read_code,
            "via": "zip",
            "size_bytes": file.size_bytes,
            "sha256": file.sha256,
        });
        let _ = state
            .db
            .insert_audit_log(
                &AuditInput {
                    request_id: ctx.request_id,
                    actor_id: Some(sess.user.id),
                    actor_name: Some(&sess.user.username),
                    actor_role: Some(&sess.user.role),
                    action: "file.download",
                    target_type: Some("file"),
                    target_id: Some(file.id),
                    target_name: Some(&file.original_name),
                    access_level: Some(&file.access_level),
                    result: "allow",
                    reason: None,
                    ip: ctx.client_ip.as_deref(),
                    user_agent: ctx.user_agent.as_deref(),
                    detail: Some(&detail),
                    summary: "파일 zip 일괄 다운로드",
                },
                &state.config.audit_log_file,
            )
            .await;
    }
    let bundle_detail = json!({
        "via": "zip",
        "requested": ids.len(),
        "added": ready.len(),
        "skipped": skipped,
        "size_bytes": ready_bytes,
    });
    let _ = state
        .db
        .insert_audit_log(
            &AuditInput {
                request_id: ctx.request_id,
                actor_id: Some(sess.user.id),
                actor_name: Some(&sess.user.username),
                actor_role: Some(&sess.user.role),
                action: "file.zip",
                target_type: Some("file"),
                target_id: None,
                target_name: Some(&zip_name),
                access_level: None,
                result: "allow",
                reason: None,
                ip: ctx.client_ip.as_deref(),
                user_agent: ctx.user_agent.as_deref(),
                detail: Some(&bundle_detail),
                summary: "파일 zip 묶음 다운로드",
            },
            &state.config.audit_log_file,
        )
        .await;

    let Ok(bytes) = tokio::fs::read(guard.path()).await else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    };
    drop(guard);

    let mut res = Response::new(Body::from(bytes));
    *res.status_mut() = StatusCode::OK;
    let h = res.headers_mut();
    h.insert(CONTENT_TYPE, HeaderValue::from_static("application/zip"));
    if let Ok(hv) = HeaderValue::from_str(&zip_size.to_string()) {
        h.insert(CONTENT_LENGTH, hv);
    }
    let disp = build_content_disposition_attachment(&zip_name);
    if let Ok(hv) = HeaderValue::from_str(&disp) {
        h.insert(CONTENT_DISPOSITION, hv);
    }
    h.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    if let Ok(hv) = HeaderValue::from_str(&ready.len().to_string()) {
        h.insert(HeaderName::from_static("x-zip-count"), hv);
    }
    if let Ok(hv) = HeaderValue::from_str(&skipped.to_string()) {
        h.insert(HeaderName::from_static("x-zip-skipped"), hv);
    }
    res
}

// ─── Executable Archive Verified Download ──────────────────────────────────

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExecDownloadRequest {
    pub password: String,
    pub otp: String,
}

pub async fn post_file_exec_download(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(pid_str): AxumPath<String>,
    Json(payload): Json<ExecDownloadRequest>,
) -> Response {
    let sess = match require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "POST /api/files/{id}/exec-download",
        true,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    let Ok(pid) = Uuid::parse_str(&pid_str) else {
        return json_err(StatusCode::NOT_FOUND, "찾을 수 없습니다");
    };
    let Ok(perms) = load_user_perms(&state, &sess.user.role).await else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    };
    let Ok(Some(file)) = state.db.find_file_by_public_id(pid, false).await else {
        return json_err(StatusCode::NOT_FOUND, "찾을 수 없습니다");
    };
    if !can_read_file_effective(&state, &sess.user, &perms, &file).await.0 {
        return json_err(StatusCode::FORBIDDEN, "권한이 없습니다");
    }
    if file.program {
        return json_err(StatusCode::FORBIDDEN, "PC 비서 배포함에서 받아 주세요.");
    }
    if !file.exec_content {
        return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다");
    }

    if payload.password.is_empty()
        || payload.password.len() > MAX_PASSWORD_BYTES
        || !verify_argon2id_password(&payload.password, &sess.user.password_hash)
    {
        let _ = state.db.record_failed_login(sess.user.id).await;
        return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다");
    }

    if !sess.user.mfa_enabled {
        return json_err(StatusCode::FORBIDDEN, "권한이 없습니다");
    }
    let Some(secret) = sess.user.mfa_secret.as_deref() else {
        return json_err(StatusCode::FORBIDDEN, "권한이 없습니다");
    };
    let otp = payload.otp.trim();
    if otp.len() != 6 || !otp.bytes().all(|b| b.is_ascii_digit()) {
        let _ = state.db.record_failed_login(sess.user.id).await;
        return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다");
    }
    let now = chrono::Utc::now().timestamp();
    let Some(step) = totp::verify_step(secret, otp, 0, now) else {
        let _ = state.db.record_failed_login(sess.user.id).await;
        return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다");
    };
    match state.db.try_advance_mfa_step(sess.user.id, step).await {
        Ok(true) => {}
        Ok(false) => {
            let _ = state.db.record_failed_login(sess.user.id).await;
            return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다");
        }
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    }

    if file.scan_status == "infected" {
        return json_err(StatusCode::FORBIDDEN, "보안 검사에서 차단된 파일입니다");
    }
    if file.scan_status != "clean" {
        return json_err(StatusCode::LOCKED, "바이러스 검사 중인 파일입니다");
    }

    let Ok(path) = storage_path_for(&state.config.storage_dir, &file.stored_name) else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    };
    if !matches!(verify_file_sha256(&path, &file.sha256).await, Ok(true)) {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "파일 무결성 검증에 실패했습니다");
    }
    let disp = build_content_disposition_attachment(&file.original_name);
    let Ok(res) = stream_stored_file_response(&path, &file.mime, file.size_bytes, disp, false).await
    else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "파일 스트리밍에 실패했습니다");
    };

    let detail = json!({
        "otp_verified": true,
        "sha256": file.sha256,
        "size_bytes": file.size_bytes,
    });
    let _ = state
        .db
        .insert_audit_log(
            &AuditInput {
                request_id: ctx.request_id,
                actor_id: Some(sess.user.id),
                actor_name: Some(&sess.user.username),
                actor_role: Some(&sess.user.role),
                action: "file.download_exec",
                target_type: Some("file"),
                target_id: Some(file.id),
                target_name: Some(&file.original_name),
                access_level: Some(&file.access_level),
                result: "allow",
                reason: None,
                ip: ctx.client_ip.as_deref(),
                user_agent: ctx.user_agent.as_deref(),
                detail: Some(&detail),
                summary: "실행 포함 압축 파일 검증 다운로드",
            },
            &state.config.audit_log_file,
        )
        .await;

    res
}

// ─── SSRF-Safe URL Fetch ───────────────────────────────────────────────────

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FetchFileRequest {
    pub url: String,
    #[serde(default)]
    pub description: Option<String>,
    pub access_level: String,
    #[serde(default)]
    pub team_id: Option<serde_json::Value>,
    #[serde(default)]
    pub folder_id: Option<serde_json::Value>,
}

pub async fn post_files_fetch(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Json(payload): Json<FetchFileRequest>,
) -> Response {
    let sess =
        match require_gated_api_session(&state, &ctx, &headers, "POST /api/files/fetch", true).await
        {
            Ok(s) => s,
            Err(res) => return res,
        };
    if !can_fetch(&sess.user.role) {
        return json_err(StatusCode::FORBIDDEN, "권한이 없습니다");
    }

    let reject_fetch = |status: StatusCode, reason: &'static str, detail: serde_json::Value| {
        let db = state.db.clone();
        let audit_file = state.config.audit_log_file.clone();
        let req_id = ctx.request_id;
        let uid = sess.user.id;
        let uname = sess.user.username.clone();
        let urole = sess.user.role.clone();
        let ip = ctx.client_ip.clone();
        let ua = ctx.user_agent.clone();
        async move {
            let _ = db
                .insert_audit_log(
                    &AuditInput {
                        request_id: req_id,
                        actor_id: Some(uid),
                        actor_name: Some(&uname),
                        actor_role: Some(&urole),
                        action: "file.fetch",
                        target_type: Some("file"),
                        target_id: None,
                        target_name: None,
                        access_level: None,
                        result: "deny",
                        reason: Some(reason),
                        ip: ip.as_deref(),
                        user_agent: ua.as_deref(),
                        detail: Some(&detail),
                        summary: "URL 파일 가져오기 거부",
                    },
                    &audit_file,
                )
                .await;
            json_err(status, FETCH_FAIL_MSG)
        }
    };

    let req_url = payload.url.trim();
    if req_url.is_empty() {
        return reject_fetch(StatusCode::BAD_REQUEST, "bad_request", json!({})).await;
    }

    let tries = state
        .db
        .count_hourly_fetch_attempts(sess.user.id)
        .await
        .unwrap_or(0);
    if tries >= 10 {
        return reject_fetch(StatusCode::TOO_MANY_REQUESTS, "rate_limited", json!({})).await;
    }

    let desc: String = match payload.description.as_deref() {
        None => String::new(),
        Some(raw) => {
            let clean: String = raw.chars().filter(|&c| !c.is_control()).collect();
            if clean.chars().count() > 500 {
                return reject_fetch(StatusCode::BAD_REQUEST, "bad_request", json!({})).await;
            }
            clean
        }
    };

    let level = payload.access_level.as_str();
    if !is_valid_access_level(level) {
        return reject_fetch(StatusCode::BAD_REQUEST, "bad_request", json!({})).await;
    }

    let team_id = if level == LEVEL_TEAM {
        let parsed = match &payload.team_id {
            Some(serde_json::Value::Number(n)) => n.as_i64(),
            Some(serde_json::Value::String(s)) => s.parse::<i64>().ok(),
            _ => None,
        };
        let Some(tid) = parsed.filter(|&v| (1..=999_999_999).contains(&v)) else {
            return reject_fetch(StatusCode::BAD_REQUEST, "bad_request", json!({})).await;
        };
        if !matches!(state.db.team_exists_active(tid).await, Ok(true)) {
            return reject_fetch(StatusCode::BAD_REQUEST, "bad_request", json!({})).await;
        }
        Some(tid)
    } else {
        None
    };

    let Ok(perms) = load_user_perms(&state, &sess.user.role).await else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    };
    if !moa_core::authz::can_upload_level(&sess.user.role, sess.user.team_id, &perms, level, team_id)
    {
        return reject_fetch(
            StatusCode::FORBIDDEN,
            "role_not_permitted",
            json!({ "target_team": team_id }),
        )
        .await;
    }

    let folder_id = match &payload.folder_id {
        None | Some(serde_json::Value::Null) => None,
        Some(serde_json::Value::Number(n)) if n.as_i64().is_some_and(|v| (1..=999_999_999).contains(&v)) => {
            n.as_i64()
        }
        Some(serde_json::Value::String(s))
            if s.parse::<i64>().is_ok_and(|v| (1..=999_999_999).contains(&v)) =>
        {
            s.parse::<i64>().ok()
        }
        _ => return reject_fetch(StatusCode::BAD_REQUEST, "bad_folder", json!({})).await,
    };

    if let Some(fid) = folder_id {
        let Ok(Some(folder)) = state.db.find_folder(fid).await else {
            return reject_fetch(StatusCode::BAD_REQUEST, "bad_folder", json!({})).await;
        };
        if !can_folder_put_effective(&state, &sess.user, &perms, &folder).await
            || !folder_fits_under(&folder.access_level, folder.team_id, level, team_id)
        {
            return reject_fetch(
                StatusCode::BAD_REQUEST,
                "bad_folder",
                json!({ "folder_id": fid }),
            )
            .await;
        }
    }

    let link = normalize_cloud_link(req_url);
    let source_url = if link.url == req_url {
        mask_short_url(req_url)
    } else {
        mask_short_url(&format!("{req_url} → {}", link.url))
    };
    if link.needs_login {
        return json_err(
            StatusCode::BAD_REQUEST,
            "이 문서는 로그인이 필요합니다. 「링크가 있는 모든 사용자」로 공개된 문서만 가져올 수 있습니다 — 공유 설정을 바꾸거나 내려받아 올리세요.",
        );
    }

    let Ok(env_hosts) = parse_env_allowed_hosts(
        state
            .config
            .fetch_allowed_hosts
            .as_deref()
            .unwrap_or(""),
    ) else {
        return reject_fetch(
            StatusCode::BAD_REQUEST,
            "host_not_allowed",
            json!({ "source_host": "?", "source_url": source_url, "provider": link.provider }),
        )
        .await;
    };
    let mut allowed_hosts = state.db.list_active_fetch_host_names().await.unwrap_or_default();
    for h in env_hosts {
        if !allowed_hosts.contains(&h) {
            allowed_hosts.push(h);
        }
    }

    let checked = match check_fetch_target(&link.url, &allowed_hosts, None).await {
        Ok(c) => c,
        Err(den) => {
            return reject_fetch(
                StatusCode::BAD_REQUEST,
                den.reason,
                json!({
                    "source_host": den.host.unwrap_or_else(|| "?".to_string()),
                    "source_url": source_url,
                    "provider": link.provider,
                }),
            )
            .await;
        }
    };

    let tmp_dir = tmp_dir_for(&state.config.storage_dir);
    let _ = tokio::fs::create_dir_all(&tmp_dir).await;
    let tmp_path = tmp_dir.join(format!("fetch-{}.tmp", Uuid::new_v4()));
    let guard = TempPathGuard::new(tmp_path.clone());

    let dl = match ssrf_safe_download(checked, guard.path(), &allowed_hosts, link.provider).await {
        Ok(d) => d,
        Err(den) => {
            if den.reason == "needs_login" {
                return json_err(
                    StatusCode::BAD_REQUEST,
                    "이 문서는 로그인이 필요합니다. 「링크가 있는 모든 사용자」로 공개된 문서만 가져올 수 있습니다 — 공유 설정을 바꾸거나 내려받아 올리세요.",
                );
            }
            return reject_fetch(
                StatusCode::BAD_REQUEST,
                den.reason,
                json!({
                    "source_host": den.host.unwrap_or_else(|| "?".to_string()),
                    "source_url": source_url,
                    "provider": link.provider,
                    "http_status": den.http_status,
                }),
            )
            .await;
        }
    };

    let Ok((clean_name, ext)) = sanitize_original_name(&dl.filename) else {
        return reject_fetch(
            StatusCode::BAD_REQUEST,
            "invalid_file",
            json!({ "source_host": dl.host, "source_ip": dl.ip }),
        )
        .await;
    };

    // Inspect head, tail, sha256
    let Ok(mut f) = tokio::fs::File::open(guard.path()).await else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    };
    let mut head = vec![0u8; SAMPLE_WINDOW_BYTES.min(dl.size_bytes as usize)];
    if f.read_exact(&mut head).await.is_err() {
        return reject_fetch(StatusCode::BAD_REQUEST, "invalid_file", json!({})).await;
    }
    let tail = if dl.size_bytes as usize > SAMPLE_WINDOW_BYTES {
        let mut t = vec![0u8; SAMPLE_WINDOW_BYTES];
        let start = (dl.size_bytes as usize - SAMPLE_WINDOW_BYTES) as u64;
        if f.seek(std::io::SeekFrom::Start(start)).await.is_ok() {
            let _ = f.read_exact(&mut t).await;
        }
        t
    } else {
        Vec::new()
    };
    drop(f);

    let Ok(verified_mime) = verify_magic_and_mime(&ext, &head, &tail) else {
        return reject_fetch(
            StatusCode::BAD_REQUEST,
            "invalid_file",
            json!({ "source_host": dl.host, "source_ip": dl.ip }),
        )
        .await;
    };

    let daily_used = state
        .db
        .user_daily_upload_bytes(sess.user.id)
        .await
        .unwrap_or(0);
    if daily_used.saturating_add(dl.size_bytes as i64) > MAX_DAILY_QUOTA_BYTES {
        return reject_fetch(
            StatusCode::BAD_REQUEST,
            "invalid_file",
            json!({ "source_host": dl.host, "source_ip": dl.ip }),
        )
        .await;
    }

    let sensitive_map = scan_file_sensitive(guard.path(), &ext);
    let sensitive_flags: Vec<String> = sensitive_map.keys().map(|s| (*s).to_string()).collect();
    if !sensitive_flags.is_empty() && matches!(level, "public" | "internal") {
        return json_err(
            StatusCode::BAD_REQUEST,
            "주민등록번호·카드번호·민감 키워드가 검출되었습니다. 「팀」 이상 등급으로 올려 주세요.",
        );
    }

    let exec_content = ext == "zip" && is_zip_exec_archive(guard.path());
    if exec_content && (sess.acting || !can_admin(&sess.user.role) || level != "admin-only") {
        return reject_fetch(
            StatusCode::BAD_REQUEST,
            "invalid_file",
            json!({ "source_host": dl.host, "source_ip": dl.ip }),
        )
        .await;
    }

    let Ok(bytes) = tokio::fs::read(guard.path()).await else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    };
    let sha256_hex_str = hex::encode(Sha256::digest(&bytes));
    drop(bytes);

    let Ok(stored_name) = new_stored_name(&ext) else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    };
    let Ok(dest_path) = storage_path_for(&state.config.storage_dir, &stored_name) else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    };
    if let Some(parent) = dest_path.parent() {
        let _ = tokio::fs::create_dir_all(parent).await;
    }

    let tmp_final = guard.disarm();
    if tokio::fs::rename(&tmp_final, &dest_path).await.is_err() {
        let copied = tokio::fs::copy(&tmp_final, &dest_path).await.is_ok();
        let _ = tokio::fs::remove_file(&tmp_final).await;
        if !copied {
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
        }
    }
    let _ = std::fs::set_permissions(&dest_path, std::fs::Permissions::from_mode(0o640));

    let public_id = Uuid::new_v4();
    let (search_tsv, _) = index_text_file(&[&clean_name, &desc]);
    let inserted_id = match state
        .db
        .insert_file(&InsertFileInput {
            public_id,
            original_name: &clean_name,
            stored_name: &stored_name,
            ext: &ext,
            mime: verified_mime,
            size_bytes: dl.size_bytes as i64,
            sha256: &sha256_hex_str,
            description: &desc,
            access_level: level,
            team_id,
            uploaded_by: sess.user.id,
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
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
        }
    };

    let detail = json!({
        "ext": ext,
        "mime": verified_mime,
        "size_bytes": dl.size_bytes,
        "sha256": sha256_hex_str,
        "owner_id": sess.user.id,
        "target_team": team_id,
        "source_host": dl.host,
        "source_ip": dl.ip,
        "hops": dl.hops,
        "source_url": source_url,
        "provider": link.provider,
        "cookie_hops": dl.cookie_hops,
    });
    let _ = state
        .db
        .insert_audit_log(
            &AuditInput {
                request_id: ctx.request_id,
                actor_id: Some(sess.user.id),
                actor_name: Some(&sess.user.username),
                actor_role: Some(&sess.user.role),
                action: "file.fetch",
                target_type: Some("file"),
                target_id: Some(inserted_id),
                target_name: Some(&clean_name),
                access_level: Some(level),
                result: "allow",
                reason: None,
                ip: ctx.client_ip.as_deref(),
                user_agent: ctx.user_agent.as_deref(),
                detail: Some(&detail),
                summary: "URL에서 파일 가져오기",
            },
            &state.config.audit_log_file,
        )
        .await;

    (
        StatusCode::CREATED,
        Json(json!({ "id": public_id.to_string(), "name": clean_name })),
    )
        .into_response()
}

// ─── Trash & Admin Fetch Hosts Pages + APIs ────────────────────────────────

pub async fn trash_page(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let Some(sess) = resolve_session_with_ip(&state, &headers, ctx.client_ip.as_deref()).await
    else {
        return redirect_found("/tbox/login?to=/tbox/trash");
    };
    if let Some(blocked) = check_forced_gate(&state, &ctx, &sess, "GET /trash", true, false).await {
        return blocked;
    }
    if let Some(blocked) =
        check_consent_gate(&state, &ctx, &sess, "GET /trash", true, Some("/tbox/trash")).await
    {
        return blocked;
    }

    let trash_all = can_admin(&sess.user.role);
    if trash_all && !sess.reauth_fresh {
        let _ = state
            .db
            .insert_audit_log(
                &AuditInput {
                    request_id: ctx.request_id,
                    actor_id: Some(sess.user.id),
                    actor_name: Some(&sess.user.username),
                    actor_role: Some(&sess.user.role),
                    action: "auth.gate",
                    target_type: Some("user"),
                    target_id: Some(sess.user.id),
                    target_name: Some(&sess.user.username),
                    access_level: None,
                    result: "deny",
                    reason: Some("reauth_required"),
                    ip: ctx.client_ip.as_deref(),
                    user_agent: ctx.user_agent.as_deref(),
                    detail: Some(&json!({ "next": "reauth", "route": "GET /trash" })),
                    summary: "전체 휴지통 접근 시 비밀번호 재인증 필요",
                },
                &state.config.audit_log_file,
            )
            .await;
        return redirect_found("/tbox/reauth?to=trash");
    }

    let prefs = parse_design_prefs(&headers, sess.user.high_contrast);
    let team_name = match sess.user.team_id {
        Some(tid) if sess.acting => state.db.get_team_name(tid).await.ok().flatten(),
        _ => None,
    };
    let opts = ShellOptions {
        title: if trash_all { "휴지통" } else { "내 휴지통" },
        active_nav: "trash",
        page_key: "trash",
        msg_top: false,
        help_key: Some("trash"),
        alerts_pwa: false,
        acting: sess.acting,
        real_role: &sess.real_role,
        acting_team_name: team_name.as_deref(),
        sidebar_collapsed: sidebar_collapsed_from_headers(&headers),
    };
    no_store_html(
        StatusCode::OK,
        canon_pages::render_trash_page(
            &state.config.public_assets_dir,
            &state.config.repo_root,
            &prefs,
            &to_page_user(&sess.user),
            &opts,
            trash_all,
        ),
    )
}

pub async fn admin_fetch_hosts_page(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let sess = match require_admin_sudo(
        &state,
        &ctx,
        &headers,
        "role:Admin",
        "GET /admin/fetch-hosts",
        true,
        Some("/tbox/admin/fetch-hosts"),
        Some("admin"),
        false,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    let prefs = parse_design_prefs(&headers, sess.user.high_contrast);
    let opts = ShellOptions {
        title: "URL 가져오기 허용 사이트",
        active_nav: "admin",
        page_key: "admin",
        msg_top: false,
        help_key: Some("fetch-hosts"),
        alerts_pwa: false,
        acting: sess.acting,
        real_role: &sess.real_role,
        acting_team_name: None,
        sidebar_collapsed: sidebar_collapsed_from_headers(&headers),
    };
    no_store_html(
        StatusCode::OK,
        canon_pages::render_admin_fetch_hosts_page(
            &state.config.public_assets_dir,
            &state.config.repo_root,
            &prefs,
            &to_page_user(&sess.user),
            &opts,
        ),
    )
}

const FETCH_HOST_RULES: &[&str] = &[
    "https 로만 나갑니다. http 주소는 넣어도 거부됩니다.",
    "정확한 호스트 이름만 넣습니다 — 와일드카드(*)는 쓸 수 없고, 하위 이름은 저마다 따로 넣어야 합니다.",
    "사내망 주소(localhost·10.·192.168. 등)와 IP 로 적은 주소는 넣어도 서버가 거부합니다.",
    "지우는 단추가 없습니다. 그만 쓰려면 「허용」을 끄세요 — 언제부터 언제까지 열려 있었는지가 남아야 하기 때문입니다.",
    "저장에는 사유와 인증 앱의 6자리 코드가 필요하고, 코드는 한 번 쓰면 다시 쓸 수 없습니다.",
];

pub async fn get_fetch_hosts(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let _sess = match require_admin_sudo(
        &state,
        &ctx,
        &headers,
        "role:Admin",
        "GET /api/fetch-hosts",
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

    let rows = state.db.list_fetch_hosts().await.unwrap_or_default();
    let hosts: Vec<serde_json::Value> = rows
        .into_iter()
        .map(|r| {
            json!({
                "id": r.id,
                "host": r.host,
                "note": r.note,
                "is_active": r.is_active,
                "created_at": r.created_at.to_rfc3339(),
                "updated_at": r.updated_at.to_rfc3339(),
                "created_by": r.created_by,
            })
        })
        .collect();
    (
        StatusCode::OK,
        Json(json!({ "hosts": hosts, "rules": FETCH_HOST_RULES })),
    )
        .into_response()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FetchHostEntryInput {
    pub host: String,
    pub is_active: bool,
    #[serde(default)]
    pub note: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FetchHostUpdatePayload {
    pub changes: Vec<FetchHostEntryInput>,
    pub reason_text: String,
    pub otp: String,
}

pub async fn post_fetch_hosts(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Json(payload): Json<FetchHostUpdatePayload>,
) -> Response {
    let sess = match require_admin_sudo(
        &state,
        &ctx,
        &headers,
        "role:Admin",
        "POST /api/fetch-hosts",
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

    let reason = payload.reason_text.trim();
    if reason.is_empty() || reason.chars().count() > 500 || reason.chars().any(char::is_control) {
        return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다");
    }
    if payload.changes.is_empty() || payload.changes.len() > FETCH_HOST_MAX_CHANGES {
        return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다");
    }

    let mut seen_hosts = HashSet::new();
    let mut specs = Vec::with_capacity(payload.changes.len());
    for entry in &payload.changes {
        let host = entry.host.trim().to_ascii_lowercase();
        if !seen_hosts.insert(host.clone()) {
            return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다");
        }
        let note = match &entry.note {
            None => None,
            Some(n) => {
                let c: String = n.chars().filter(|&ch| !ch.is_control()).collect();
                let t = c.trim().to_string();
                if t.chars().count() > 200 {
                    return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다");
                }
                Some(t)
            }
        };
        specs.push(FetchHostChangeSpec {
            host,
            active: entry.is_active,
            note,
        });
    }

    if !sess.user.mfa_enabled {
        return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다");
    }
    let Some(secret) = sess.user.mfa_secret.as_deref() else {
        return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다");
    };
    let otp = payload.otp.trim();
    if otp.len() != 6 || !otp.bytes().all(|b| b.is_ascii_digit()) {
        return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다");
    }
    let now = chrono::Utc::now().timestamp();
    let Some(step) = totp::verify_step(secret, otp, 0, now) else {
        let _ = state.db.record_failed_login(sess.user.id).await;
        return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다");
    };
    if !matches!(state.db.try_advance_mfa_step(sess.user.id, step).await, Ok(true)) {
        let _ = state.db.record_failed_login(sess.user.id).await;
        return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다");
    }

    for spec in &specs {
        if !is_valid_fetch_host_format(&spec.host) || is_ip_or_numeric_host(&spec.host) {
            return json_err(
                StatusCode::BAD_REQUEST,
                "호스트 이름 형식이 올바르지 않거나 IP 주소는 허용되지 않습니다",
            );
        }
    }

    match state
        .db
        .apply_fetch_host_changes_tx(sess.user.id, &specs)
        .await
    {
        Ok(applied) if applied.is_empty() => {
            json_err(StatusCode::BAD_REQUEST, "바뀐 내용이 없습니다")
        }
        Ok(applied) => {
            let count = applied.len();
            for ch in applied {
                let detail = json!({
                    "otp_verified": true,
                    "reason_text": reason,
                    "before": ch.before.map(|(a, n)| json!({ "is_active": a, "note": n })),
                    "after": { "is_active": ch.after.0, "note": ch.after.1 },
                });
                let _ = state
                    .db
                    .insert_audit_log(
                        &AuditInput {
                            request_id: ctx.request_id,
                            actor_id: Some(sess.user.id),
                            actor_name: Some(&sess.user.username),
                            actor_role: Some(&sess.user.role),
                            action: "fetch_host.change",
                            target_type: Some("system"),
                            target_id: None,
                            target_name: Some(&ch.host),
                            access_level: None,
                            result: "allow",
                            reason: None,
                            ip: ctx.client_ip.as_deref(),
                            user_agent: ctx.user_agent.as_deref(),
                            detail: Some(&detail),
                            summary: "URL 가져오기 허용 사이트 변경",
                        },
                        &state.config.audit_log_file,
                    )
                    .await;
            }
            (
                StatusCode::OK,
                Json(json!({ "ok": true, "updated": count })),
            )
                .into_response()
        }
        Err(_) => json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    }
}

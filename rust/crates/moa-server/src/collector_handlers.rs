#![forbid(unsafe_code)]

use axum::extract::{Extension, Multipart, Query, State};
use axum::http::header::CACHE_CONTROL;
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use moa_core::atlas_collector::{
    build_manual_collector_doc, build_table_json_values, compute_content_sha256,
    extract_documents_from_upload, is_security_excluded, normalize_notion_id,
    pseudonymize_speaker, scrub_inline_phi, ParsedUploadDoc, DEFAULT_SECURITY_KEYWORDS,
    MAX_ZIP_TOTAL_BYTES,
};
use moa_core::atlas_connectors::{
    discover_notion_accessible_items, sync_notion_subtree, sync_notion_workspace,
    NOTION_ROOT_ACCESS_DENIED_PREFIX,
};
use moa_core::atlas_crypto::decrypt_connector_secret;
use moa_core::atlas_profiler::{classify_topics, extract_period_months, period_bounds};
use moa_core::authz::can_admin;
use moa_core::mhub::{build_telegram_archive_markdown, parse_telegram_update, TelegramBotClient};
use moa_core::sensitive::scan_text_sensitive;
use moa_core::RequestContext;
use moa_db::atlas::{
    AtlasCollectorDepartmentRow, AtlasConnectionPublic, AtlasConnectionSecretRow,
    UpsertAtlasAssetInput, UpsertAtlasBlockInput,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::atlas_handlers::{
    can_access_atlas, default_notion_oauth_redirect_uri, is_valid_dept_code,
    load_notion_oauth_app_resolved, refresh_company_workboard_internal, write_atlas_audit,
};
use crate::middleware::require_gated_api_session;
use crate::router::AppState;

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

#[derive(Debug, Default, Serialize)]
struct CollectionOutcomeCounts {
    total_seen: i32,
    inserted: i32,
    updated: i32,
    skipped_unchanged: i32,
    skipped_cross_dept: i32,
    skipped_duplicate_content: i32,
    skipped_security: i32,
    items: Vec<Value>,
}

async fn ingest_docs_zero_duplicate(
    state: &AppState,
    sess: &moa_db::auth::SessionUser,
    dept: &AtlasCollectorDepartmentRow,
    source_mode: &str,
    docs: &[ParsedUploadDoc],
    warnings: &[String],
    skipped_binary_count: usize,
) -> Result<(CollectionOutcomeCounts, moa_db::atlas::AtlasCollectorRunRow), String> {
    let mut counts = CollectionOutcomeCounts::default();
    let visibility = match dept.default_sensitivity.as_str() {
        "private" | "team" | "company" => dept.default_sensitivity.as_str(),
        _ => "company",
    };

    for doc in docs {
        counts.total_seen += 1;

        // 1. Security keyword exclusion (default + department-specific like "TU 계정")
        if let Some(reason) = is_security_excluded(
            &doc.title,
            &doc.folder_trail,
            &doc.body_text,
            &dept.exclude_keywords,
        ) {
            counts.skipped_security += 1;
            if counts.items.len() < 40 {
                counts.items.push(json!({
                    "title": doc.title,
                    "status": "skipped_security",
                    "detail": reason,
                }));
            }
            continue;
        }

        // 2. Canonical key check (ownership + change detection)
        if let Ok(Some(existing)) = state
            .db
            .find_collector_registry_by_key(&doc.canonical_key)
            .await
        {
            if existing.owner_dept_code != dept.dept_code {
                counts.skipped_cross_dept += 1;
                if counts.items.len() < 40 {
                    counts.items.push(json!({
                        "title": doc.title,
                        "status": "skipped_cross_dept",
                        "detail": format!("이미 '{}' 부서에 귀속됨", existing.owner_dept_code),
                    }));
                }
                continue;
            }
            if existing.content_sha256 == doc.content_sha256 {
                counts.skipped_unchanged += 1;
                if counts.items.len() < 40 {
                    counts.items.push(json!({
                        "title": doc.title,
                        "status": "skipped_unchanged",
                        "detail": "내용 변경 없음",
                    }));
                }
                continue;
            }
            // Same dept + updated content -> update asset & registry
            let asset_id = persist_parsed_doc(state, sess, dept, visibility, doc).await?;
            let _ = state
                .db
                .upsert_collector_registry(
                    &doc.canonical_key,
                    &doc.source_system,
                    &doc.external_id,
                    &dept.dept_code,
                    Some(asset_id),
                    &doc.content_sha256,
                    &doc.title,
                )
                .await;
            counts.updated += 1;
            if counts.items.len() < 40 {
                counts.items.push(json!({
                    "title": doc.title,
                    "status": "updated",
                    "detail": doc.meta_note,
                }));
            }
            continue;
        }

        // 3. Content SHA-256 duplicate check across all departments
        if let Ok(Some(dup)) = state
            .db
            .find_collector_registry_by_sha(&doc.content_sha256)
            .await
        {
            counts.skipped_duplicate_content += 1;
            if counts.items.len() < 40 {
                counts.items.push(json!({
                    "title": doc.title,
                    "status": "skipped_duplicate_content",
                    "detail": format!("동일 본문 존재 ({} · {})", dup.owner_dept_code, dup.title),
                }));
            }
            continue;
        }

        // 4. Insert new asset + blocks + collector registry
        let asset_id = persist_parsed_doc(state, sess, dept, visibility, doc).await?;
        let _ = state
            .db
            .upsert_collector_registry(
                &doc.canonical_key,
                &doc.source_system,
                &doc.external_id,
                &dept.dept_code,
                Some(asset_id),
                &doc.content_sha256,
                &doc.title,
            )
            .await;
        counts.inserted += 1;
        if counts.items.len() < 40 {
            counts.items.push(json!({
                "title": doc.title,
                "status": "inserted",
                "detail": doc.meta_note,
            }));
        }
    }

    if counts.inserted > 0 || counts.updated > 0 {
        let _ = state.db.touch_department_collected_at(&dept.dept_code).await;
    }

    let detail_json = json!({
        "skipped_binary_count": skipped_binary_count,
        "warnings": warnings,
        "sample_items": counts.items,
    });

    let run = state
        .db
        .insert_collector_run(
            &dept.dept_code,
            source_mode,
            sess.user.id,
            counts.total_seen,
            counts.inserted,
            counts.updated,
            counts.skipped_unchanged,
            counts.skipped_cross_dept,
            counts.skipped_duplicate_content,
            counts.skipped_security,
            &detail_json,
        )
        .await
        .map_err(|_| "수집 실행 이력 저장 실패".to_string())?;

    // Trigger zero-cost incremental workboard refresh if anything changed
    if counts.inserted > 0 || counts.updated > 0 {
        let _ = refresh_company_workboard_internal(state, sess, false, None).await;
    }

    Ok((counts, run))
}

async fn persist_parsed_doc(
    state: &AppState,
    sess: &moa_db::auth::SessionUser,
    dept: &AtlasCollectorDepartmentRow,
    visibility: &str,
    doc: &ParsedUploadDoc,
) -> Result<i64, String> {
    let sens_map = scan_text_sensitive(&doc.body_text);
    let sens_json = json!(sens_map);
    let summary: String = doc
        .body_text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .take(3)
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(220)
        .collect();
    let (headers_json, rows_json) = build_table_json_values(&doc.table_headers, &doc.table_rows);
    let row_cnt = doc.table_rows.len() as i32;
    let block_kind = if !doc.table_headers.is_empty() {
        "sheet_table"
    } else {
        "notion_section"
    };

    let a_in = UpsertAtlasAssetInput {
        connection_id: None,
        source_system: &doc.source_system,
        external_id: &doc.external_id,
        external_url: "",
        folder_trail: &doc.folder_trail,
        title: &doc.title,
        summary: &summary,
        dept_code: &dept.dept_code,
        doc_genre: &doc.doc_genre,
        work_status: "active",
        is_reference_archive: false,
        owner_user_id: sess.user.id,
        team_id: sess.user.team_id,
        visibility,
        sensitivity_flags: &sens_json,
        period_min: &doc.period_min,
        period_max: &doc.period_max,
        covered_months: &doc.covered_months,
        topic_tags: &doc.topic_tags,
        sheet_or_tab_names: &[],
        row_count: row_cnt,
        block_count: 1,
        byte_size: doc.body_text.len() as i64,
        file_ext: &doc.file_ext,
        content_sha256: &doc.content_sha256,
    };

    let b_in = UpsertAtlasBlockInput {
        block_index: 0,
        block_kind,
        block_title: &doc.title,
        location_label: &doc.folder_trail,
        headers_json: &headers_json,
        rows_json: &rows_json,
        plain_text: &doc.body_text,
        period_months: &doc.covered_months,
        topic_tags: &doc.topic_tags,
        row_count: row_cnt,
        block_sha256: &doc.content_sha256,
    };

    state
        .db
        .upsert_atlas_asset_with_children(&a_in, &[], &[b_in])
        .await
        .map_err(|_| format!("수집 문서 저장 실패: {}", doc.title))
}

pub async fn get_collector_status(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let sess = match require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "GET /atlas/api/collector/status",
        false,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    if !can_access_atlas(&sess.user) {
        return json_err(StatusCode::FORBIDDEN, "데이터 수집기 접근 권한이 없습니다");
    }
    let departments = state
        .db
        .list_collector_departments()
        .await
        .unwrap_or_default();
    let runs = state.db.list_collector_runs(20).await.unwrap_or_default();
    let registry = state
        .db
        .list_collector_registry_recent(40)
        .await
        .unwrap_or_default();

    let conns = state
        .db
        .list_atlas_connections(sess.user.id, can_admin(&sess.user.role))
        .await
        .unwrap_or_default();
    let notion_conns: Vec<Value> = conns
        .iter()
        .filter(|c| c.provider == "notion" && c.has_secret)
        .map(|c| {
            let auth_mode = c
                .config_json
                .get("auth_mode")
                .and_then(|v| v.as_str())
                .unwrap_or("internal");
            json!({
                "public_id": c.public_id,
                "label": c.label,
                "account_hint": c.account_hint,
                "auth_mode": auth_mode,
                "status": c.status,
                "updated_at": c.updated_at,
            })
        })
        .collect();
    let notion_ready = !notion_conns.is_empty();
    let notion_oauth_resolved = if can_admin(&sess.user.role) {
        load_notion_oauth_app_resolved(&state).await
    } else {
        None
    };
    let default_redir = default_notion_oauth_redirect_uri(&state);
    let notion_oauth_app = match notion_oauth_resolved {
        Some(cfg) => json!({
            "configured": true,
            "source": cfg.source,
            "client_id": cfg.client_id,
            "redirect_uri": cfg.redirect_uri,
            "default_redirect_uri": default_redir,
        }),
        None => json!({
            "configured": false,
            "source": "none",
            "client_id": "",
            "redirect_uri": default_redir,
            "default_redirect_uri": default_redir,
        }),
    };
    let tg_plat = state.db.get_mhub_platform("telegram").await.ok().flatten();
    let telegram_ready = tg_plat
        .as_ref()
        .is_some_and(|p| p.mode == "live" && p.encrypted_secret.as_ref().is_some_and(|b| !b.is_empty()));

    no_store_json(
        StatusCode::OK,
        json!({
            "departments": departments,
            "runs": runs,
            "registry": registry,
            "default_security_keywords": DEFAULT_SECURITY_KEYWORDS,
            "notion_ready": notion_ready,
            "notion_connections": notion_conns,
            "notion_oauth_app": notion_oauth_app,
            "telegram_ready": telegram_ready,
            "is_admin": can_admin(&sess.user.role),
        }),
    )
}

#[derive(Deserialize)]
pub struct UpsertCollectorDeptBody {
    pub dept_code: String,
    pub dept_name: String,
    pub domain: Option<String>,
    pub notion_root_id: Option<String>,
    pub notion_root_label: Option<String>,
    pub exclude_keywords: Option<Vec<String>>,
    pub default_sensitivity: Option<String>,
}

pub async fn post_collector_department(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Json(body): Json<UpsertCollectorDeptBody>,
) -> Response {
    let sess = match require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "POST /atlas/api/collector/departments",
        true,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    if !can_admin(&sess.user.role) || sess.acting {
        return json_err(StatusCode::FORBIDDEN, "관리자만 부서 수집 규칙을 변경할 수 있습니다");
    }
    let code = body.dept_code.trim();
    if !is_valid_dept_code(code) {
        return json_err(StatusCode::BAD_REQUEST, "부서 코드는 영소문자·숫자·밑줄(1~48자)만 허용됩니다");
    }
    let name = body.dept_name.trim();
    if name.is_empty() || name.chars().count() > 80 {
        return json_err(StatusCode::BAD_REQUEST, "부서명은 1~80자여야 합니다");
    }
    let domain = body.domain.as_deref().unwrap_or("general").trim();
    let root_raw = body.notion_root_id.as_deref().unwrap_or("").trim();
    let notion_root_id = if root_raw.is_empty() {
        String::new()
    } else if let Some(norm) = normalize_notion_id(root_raw) {
        norm
    } else {
        return json_err(
            StatusCode::BAD_REQUEST,
            "올바른 노션 페이지 ID(32자리 16진수) 또는 노션 URL을 입력하세요",
        );
    };

    // Enforce 1-Notion-root-1-department exclusivity
    if !notion_root_id.is_empty() {
        if let Ok(Some(owner)) = state.db.find_dept_by_notion_root(&notion_root_id).await {
            if owner != code {
                return json_err(
                    StatusCode::CONFLICT,
                    &format!("이 노션 루트 ID는 이미 '{owner}' 부서에 배정되어 있습니다 (1루트 1부서 원칙)"),
                );
            }
        }
    }

    let root_label = body
        .notion_root_label
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(name);
    let excludes: Vec<String> = body
        .exclude_keywords
        .unwrap_or_default()
        .into_iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty() && s.chars().count() <= 40)
        .take(20)
        .collect();
    let sens = match body.default_sensitivity.as_deref().map(str::trim) {
        Some("private") => "private",
        Some("team") => "team",
        _ => "company",
    };

    if let Err(e) = state
        .db
        .upsert_collector_department(
            code,
            name,
            domain,
            &notion_root_id,
            root_label,
            &excludes,
            sens,
        )
        .await
    {
        if moa_db::is_unique_violation(&e) {
            return json_err(StatusCode::CONFLICT, "중복된 노션 루트 ID입니다");
        }
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "부서 수집 규칙 저장 실패");
    }

    write_atlas_audit(
        &state,
        &ctx,
        &sess.user,
        "atlas.collector.dept_upsert",
        Some("atlas_department"),
        None,
        Some(code),
        "allow",
        Some(&json!({ "notion_root_id": notion_root_id, "excludes": excludes })),
        "부서별 수집기 범위·제외 키워드 갱신",
    )
    .await;

    let departments = state
        .db
        .list_collector_departments()
        .await
        .unwrap_or_default();
    no_store_json(StatusCode::OK, json!({ "ok": true, "departments": departments }))
}

pub async fn post_collector_upload(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    mut multipart: Multipart,
) -> Response {
    let sess = match require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "POST /atlas/api/collector/upload",
        true,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    if !can_access_atlas(&sess.user) || sess.acting {
        return json_err(StatusCode::FORBIDDEN, "데이터 수집 업로드 권한이 없습니다");
    }

    let mut dept_code = String::from("strategy");
    let mut mode = String::from("auto");
    let mut files: Vec<(String, Vec<u8>)> = Vec::new();
    let mut total_upload_bytes = 0usize;

    while let Ok(Some(field)) = multipart.next_field().await {
        let name = field.name().unwrap_or("").to_string();
        if name == "dept_code" {
            if let Ok(v) = field.text().await {
                if !v.trim().is_empty() {
                    dept_code = v.trim().to_string();
                }
            }
        } else if name == "mode" {
            if let Ok(v) = field.text().await {
                if !v.trim().is_empty() {
                    mode = v.trim().to_string();
                }
            }
        } else if name == "file" || name == "files" {
            let fname = field
                .file_name()
                .map(str::to_string)
                .unwrap_or_else(|| "upload.txt".to_string());
            let Ok(data) = field.bytes().await else {
                return json_err(StatusCode::BAD_REQUEST, "업로드 파일 본문을 읽지 못했습니다");
            };
            total_upload_bytes += data.len();
            if total_upload_bytes > MAX_ZIP_TOTAL_BYTES {
                return json_err(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    "총 업로드 용량이 50MB 제한을 초과했습니다",
                );
            }
            files.push((fname, data.to_vec()));
        }
    }

    if files.is_empty() {
        return json_err(StatusCode::BAD_REQUEST, "업로드할 파일을 선택해 주세요");
    }
    if !is_valid_dept_code(&dept_code) {
        return json_err(StatusCode::BAD_REQUEST, "올바르지 않은 부서 코드입니다");
    }
    let Some(dept) = state
        .db
        .get_collector_department(&dept_code)
        .await
        .ok()
        .flatten()
    else {
        return json_err(StatusCode::NOT_FOUND, "등록되지 않은 부서입니다");
    };

    let salt = state.config.app_secret.as_bytes();
    let mut all_docs = Vec::new();
    let mut all_warnings = Vec::new();
    let mut skipped_binary = 0usize;

    for (fname, bytes) in &files {
        match extract_documents_from_upload(fname, bytes, &dept_code, &mode, salt) {
            Ok(mut rep) => {
                all_docs.append(&mut rep.docs);
                all_warnings.append(&mut rep.warnings);
                skipped_binary += rep.skipped_binary_count;
            }
            Err(err_msg) => {
                return json_err(StatusCode::BAD_REQUEST, &err_msg);
            }
        }
    }

    let source_mode = match mode.as_str() {
        "notion_zip" => "notion_zip",
        "kakao_txt" => "kakao_txt",
        "telegram_json" => "telegram_json",
        _ => "upload_auto",
    };

    match ingest_docs_zero_duplicate(
        &state,
        &sess,
        &dept,
        source_mode,
        &all_docs,
        &all_warnings,
        skipped_binary,
    )
    .await
    {
        Ok((counts, run)) => {
            write_atlas_audit(
                &state,
                &ctx,
                &sess.user,
                "atlas.collector.upload",
                Some("atlas_collector_run"),
                Some(run.id),
                Some(&dept_code),
                "allow",
                Some(&json!({
                    "mode": source_mode,
                    "inserted": counts.inserted,
                    "updated": counts.updated,
                    "skipped_security": counts.skipped_security,
                    "skipped_cross_dept": counts.skipped_cross_dept,
                    "skipped_duplicate_content": counts.skipped_duplicate_content,
                })),
                &format!(
                    "부서 '{}' 파일 수집 완료 (신규 {}, 갱신 {}, 중복/보안제외 {})",
                    dept.dept_name,
                    counts.inserted,
                    counts.updated,
                    counts.skipped_unchanged
                        + counts.skipped_cross_dept
                        + counts.skipped_duplicate_content
                        + counts.skipped_security
                ),
            )
            .await;

            no_store_json(
                StatusCode::OK,
                json!({
                    "ok": true,
                    "counts": counts,
                    "skipped_binary_count": skipped_binary,
                    "warnings": all_warnings,
                    "run": run,
                }),
            )
        }
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, &e),
    }
}

#[derive(Deserialize)]
pub struct CollectorManualBody {
    pub dept_code: String,
    pub title: String,
    pub content: String,
    pub source_hint: Option<String>,
    pub external_id: Option<String>,
}

pub async fn post_collector_manual(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Json(body): Json<CollectorManualBody>,
) -> Response {
    let sess = match require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "POST /atlas/api/collector/manual",
        true,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    if !can_access_atlas(&sess.user) || sess.acting {
        return json_err(StatusCode::FORBIDDEN, "수집기 직접 입력 권한이 없습니다");
    }
    let dept_code = body.dept_code.trim();
    if !is_valid_dept_code(dept_code) {
        return json_err(StatusCode::BAD_REQUEST, "올바르지 않은 부서 코드입니다");
    }
    let title = body.title.trim();
    let content = body.content.trim();
    if title.is_empty() || title.chars().count() > 180 {
        return json_err(StatusCode::BAD_REQUEST, "문서 제목은 1~180자여야 합니다");
    }
    if content.is_empty() || content.len() > 1_000_000 {
        return json_err(StatusCode::BAD_REQUEST, "본문 내용을 입력해 주세요 (최대 1MB)");
    }
    let Some(dept) = state
        .db
        .get_collector_department(dept_code)
        .await
        .ok()
        .flatten()
    else {
        return json_err(StatusCode::NOT_FOUND, "등록되지 않은 부서입니다");
    };

    let doc = build_manual_collector_doc(
        dept_code,
        title,
        content,
        body.source_hint.as_deref().unwrap_or("직접 입력"),
        body.external_id.as_deref(),
    );

    match ingest_docs_zero_duplicate(&state, &sess, &dept, "manual_paste", &[doc], &[], 0).await {
        Ok((counts, run)) => {
            write_atlas_audit(
                &state,
                &ctx,
                &sess.user,
                "atlas.collector.manual",
                Some("atlas_collector_run"),
                Some(run.id),
                Some(title),
                "allow",
                Some(&json!({ "dept_code": dept_code, "inserted": counts.inserted, "updated": counts.updated })),
                "수집기 직접 입력 저장",
            )
            .await;
            no_store_json(StatusCode::OK, json!({ "ok": true, "counts": counts, "run": run }))
        }
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, &e),
    }
}

#[derive(Deserialize)]
pub struct CollectorSyncDeptBody {
    pub dept_code: String,
    pub max_items: Option<usize>,
    pub connection_id: Option<String>,
    pub sync_mode: Option<String>,
}

#[derive(Deserialize)]
pub struct CollectorDiscoverQuery {
    pub connection_id: Option<String>,
    pub max_items: Option<usize>,
}

#[derive(Deserialize, Default)]
pub struct CollectorSyncAllBody {
    pub connection_id: Option<String>,
}

fn pick_best_notion_connection<'a>(
    conns: &'a [AtlasConnectionPublic],
    preferred_id: Option<&str>,
) -> Option<&'a AtlasConnectionPublic> {
    if let Some(raw) = preferred_id.map(str::trim).filter(|s| !s.is_empty()) {
        if let Ok(uid) = Uuid::parse_str(raw) {
            if let Some(found) = conns
                .iter()
                .find(|c| c.provider == "notion" && c.has_secret && c.public_id == uid)
            {
                return Some(found);
            }
        }
    }
    // Prefer newest OAuth Notion connection over legacy internal token when multiple exist
    if let Some(oauth_conn) = conns.iter().find(|c| {
        c.provider == "notion"
            && c.has_secret
            && c.config_json
                .get("auth_mode")
                .and_then(|v| v.as_str())
                == Some("oauth")
    }) {
        return Some(oauth_conn);
    }
    conns.iter().find(|c| c.provider == "notion" && c.has_secret)
}

async fn resolve_active_notion_token(
    state: &AppState,
    user_id: i64,
    preferred_id: Option<&str>,
) -> Result<(AtlasConnectionSecretRow, String), Response> {
    let conns = state
        .db
        .list_atlas_connections(user_id, true)
        .await
        .unwrap_or_default();
    let Some(notion_pub) = pick_best_notion_connection(&conns, preferred_id) else {
        return Err(json_err(
            StatusCode::BAD_REQUEST,
            "연동된 노션 연결이 없습니다. '노션 OAuth 연결' 또는 '계보 · 커넥터'에서 노션을 먼저 연결해 주세요.",
        ));
    };
    let Some(conn_sec) = state
        .db
        .find_atlas_connection_secret_by_public_id(notion_pub.public_id)
        .await
        .ok()
        .flatten()
    else {
        return Err(json_err(StatusCode::NOT_FOUND, "노션 연결 비밀키를 찾을 수 없습니다"));
    };
    let (Some(ct), Some(nn)) = (
        conn_sec.encrypted_secret.as_deref(),
        conn_sec.secret_nonce.as_deref(),
    ) else {
        return Err(json_err(StatusCode::BAD_REQUEST, "노션 API 토큰이 저장되지 않았습니다"));
    };
    let token_bytes =
        decrypt_connector_secret(&state.config.app_secret, "provider:notion", ct, nn)
            .map_err(|e| json_err(StatusCode::INTERNAL_SERVER_ERROR, &e))?;
    let token = String::from_utf8_lossy(&token_bytes).trim().to_string();
    Ok((conn_sec, token))
}

pub async fn get_collector_notion_discover(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Query(q): Query<CollectorDiscoverQuery>,
) -> Response {
    let sess = match require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "GET /atlas/api/collector/notion-discover",
        false,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    if !can_admin(&sess.user.role) || sess.acting {
        return json_err(StatusCode::FORBIDDEN, "관리자만 노션 접근 가능 페이지를 진단할 수 있습니다");
    }
    let (conn_sec, token) =
        match resolve_active_notion_token(&state, sess.user.id, q.connection_id.as_deref()).await {
            Ok(v) => v,
            Err(res) => return res,
        };
    let cap = q.max_items.unwrap_or(50).clamp(5, 100);
    match discover_notion_accessible_items(&token, cap).await {
        Ok(rep) => {
            let auth_mode = conn_sec
                .config_json
                .get("auth_mode")
                .and_then(|v| v.as_str())
                .unwrap_or("internal");
            no_store_json(
                StatusCode::OK,
                json!({
                    "ok": true,
                    "connection_id": conn_sec.public_id,
                    "connection_label": conn_sec.label,
                    "auth_mode": auth_mode,
                    "bot_name": rep.bot_name,
                    "workspace_name": rep.workspace_name,
                    "owner_email": rep.owner_email,
                    "accessible_count": rep.accessible_count,
                    "items": rep.items,
                }),
            )
        }
        Err(e) => json_err(StatusCode::UNPROCESSABLE_ENTITY, &e),
    }
}

pub async fn post_collector_notion_sync(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Json(body): Json<CollectorSyncDeptBody>,
) -> Response {
    let sess = match require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "POST /atlas/api/collector/notion-sync",
        true,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    if !can_admin(&sess.user.role) || sess.acting {
        return json_err(StatusCode::FORBIDDEN, "관리자만 노션 API 동기화를 실행할 수 있습니다");
    }
    let dept_code = body.dept_code.trim();
    let Some(dept) = state
        .db
        .get_collector_department(dept_code)
        .await
        .ok()
        .flatten()
    else {
        return json_err(StatusCode::NOT_FOUND, "등록되지 않은 부서입니다");
    };

    let (conn_sec, token) =
        match resolve_active_notion_token(&state, sess.user.id, body.connection_id.as_deref()).await
        {
            Ok(v) => v,
            Err(res) => return res,
        };

    let max_items = body.max_items.unwrap_or(60).clamp(5, 150);
    let sync_mode = body
        .sync_mode
        .as_deref()
        .unwrap_or("auto")
        .trim()
        .to_ascii_lowercase();
    let (collected, effective_mode) =
        if sync_mode == "accessible" || dept.notion_root_id.trim().is_empty() {
            match sync_notion_workspace(&token, max_items).await {
                Ok(c) => (c, "notion_accessible"),
                Err(e) => return json_err(StatusCode::BAD_GATEWAY, &e),
            }
        } else {
            match sync_notion_subtree(&token, &dept.notion_root_id, max_items).await {
                Ok(c) => (c, "notion_root"),
                Err(e) => {
                    if let Some(clean_msg) = e.strip_prefix(NOTION_ROOT_ACCESS_DENIED_PREFIX) {
                        return json_err(StatusCode::UNPROCESSABLE_ENTITY, clean_msg);
                    }
                    return json_err(StatusCode::BAD_GATEWAY, &e);
                }
            }
        };

    let docs = collected_notion_to_parsed(&dept, collected);
    match ingest_docs_zero_duplicate(&state, &sess, &dept, effective_mode, &docs, &[], 0).await {
        Ok((counts, run)) => {
            let _ = state
                .db
                .update_atlas_connection_status(
                    conn_sec.id,
                    "active",
                    Some(counts.inserted + counts.updated),
                    "",
                    false,
                )
                .await;
            no_store_json(
                StatusCode::OK,
                json!({
                    "ok": true,
                    "sync_mode": effective_mode,
                    "connection_label": conn_sec.label,
                    "counts": counts,
                    "run": run,
                }),
            )
        }
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, &e),
    }
}

fn collected_notion_to_parsed(
    dept: &AtlasCollectorDepartmentRow,
    collected: Vec<moa_core::atlas_connectors::CollectedAsset>,
) -> Vec<ParsedUploadDoc> {
    let mut docs = Vec::new();
    for item in collected {
        let plain = item
            .blocks
            .iter()
            .map(|b| b.plain_text.as_str())
            .collect::<Vec<_>>()
            .join("\n\n");
        let norm_id = normalize_notion_id(&item.external_id).unwrap_or(item.external_id.clone());
        let sha = compute_content_sha256(&plain);
        let (headers, rows) = item
            .blocks
            .first()
            .map(|b| {
                let h = b
                    .headers_json
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .filter_map(|v| v.as_str().map(str::to_string))
                            .collect()
                    })
                    .unwrap_or_default();
                let r = b
                    .rows_json
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .filter_map(|row| {
                                row.as_array().map(|cells| {
                                    cells
                                        .iter()
                                        .map(|c| c.as_str().unwrap_or("").to_string())
                                        .collect()
                                })
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                (h, r)
            })
            .unwrap_or_default();
        docs.push(ParsedUploadDoc {
            canonical_key: format!("notion:{norm_id}"),
            source_system: item.source_system,
            external_id: norm_id,
            title: item.title,
            folder_trail: if item.folder_trail.is_empty() {
                format!("Notion API / {}", dept.dept_name)
            } else {
                item.folder_trail
            },
            file_ext: "md".to_string(),
            doc_genre: item.doc_genre,
            body_text: plain,
            content_sha256: sha,
            table_headers: headers,
            table_rows: rows,
            covered_months: item.covered_months,
            period_min: item.period_min,
            period_max: item.period_max,
            topic_tags: item.topic_tags,
            meta_note: "Notion API 부서 루트 동기화".to_string(),
        });
    }
    docs
}

pub async fn post_collector_notion_sync_all(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    body: Option<Json<CollectorSyncAllBody>>,
) -> Response {
    let sess = match require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "POST /atlas/api/collector/notion-sync-all",
        true,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    if !can_admin(&sess.user.role) || sess.acting {
        return json_err(StatusCode::FORBIDDEN, "관리자만 전 부서 노션 일괄 동기화를 실행할 수 있습니다");
    }
    let pref_conn = body.and_then(|Json(b)| b.connection_id);
    let (conn_sec, token) =
        match resolve_active_notion_token(&state, sess.user.id, pref_conn.as_deref()).await {
            Ok(v) => v,
            Err(res) => return res,
        };

    let depts = state
        .db
        .list_collector_departments()
        .await
        .unwrap_or_default();
    let mut results = Vec::new();
    let mut total_inserted = 0i32;
    let mut total_updated = 0i32;

    for dept in &depts {
        if dept.notion_root_id.trim().is_empty() {
            continue;
        }
        match sync_notion_subtree(&token, &dept.notion_root_id, 50).await {
            Ok(collected) => {
                let docs = collected_notion_to_parsed(dept, collected);
                match ingest_docs_zero_duplicate(&state, &sess, dept, "notion_api_all", &docs, &[], 0).await {
                    Ok((counts, _run)) => {
                        total_inserted += counts.inserted;
                        total_updated += counts.updated;
                        results.push(json!({
                            "dept_code": dept.dept_code,
                            "dept_name": dept.dept_name,
                            "ok": true,
                            "total_seen": counts.total_seen,
                            "inserted": counts.inserted,
                            "updated": counts.updated,
                            "skipped_unchanged": counts.skipped_unchanged,
                            "skipped_security": counts.skipped_security,
                        }));
                    }
                    Err(e) => results.push(json!({
                        "dept_code": dept.dept_code,
                        "dept_name": dept.dept_name,
                        "ok": false,
                        "error": e,
                    })),
                }
            }
            Err(e) => {
                let clean = e
                    .strip_prefix(NOTION_ROOT_ACCESS_DENIED_PREFIX)
                    .unwrap_or(&e);
                results.push(json!({
                    "dept_code": dept.dept_code,
                    "dept_name": dept.dept_name,
                    "ok": false,
                    "error": clean,
                }));
            }
        }
    }

    let _ = state
        .db
        .update_atlas_connection_status(
            conn_sec.id,
            "active",
            Some(total_inserted + total_updated),
            "",
            false,
        )
        .await;

    no_store_json(
        StatusCode::OK,
        json!({
            "ok": true,
            "total_inserted": total_inserted,
            "total_updated": total_updated,
            "departments": results,
        }),
    )
}

pub async fn post_collector_telegram_sync(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Json(body): Json<CollectorSyncDeptBody>,
) -> Response {
    let sess = match require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "POST /atlas/api/collector/telegram-sync",
        true,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    if !can_admin(&sess.user.role) || sess.acting {
        return json_err(StatusCode::FORBIDDEN, "관리자만 텔레그램 봇 아카이브 동기화를 실행할 수 있습니다");
    }
    let dept_code = body.dept_code.trim();
    let Some(dept) = state
        .db
        .get_collector_department(dept_code)
        .await
        .ok()
        .flatten()
    else {
        return json_err(StatusCode::NOT_FOUND, "등록되지 않은 부서입니다");
    };

    let Some(plat) = state.db.get_mhub_platform("telegram").await.ok().flatten() else {
        return json_err(StatusCode::BAD_REQUEST, "텔레그램 플랫폼 설정이 없습니다");
    };
    let (Some(ct), Some(nn)) = (
        plat.encrypted_secret.as_deref(),
        plat.secret_nonce.as_deref(),
    ) else {
        return json_err(
            StatusCode::BAD_REQUEST,
            "텔레그램 봇 토큰이 등록되지 않았습니다. 통합 메신저(/hub/) 연결 설정에서 봇 토큰을 먼저 등록하세요.",
        );
    };
    let tok_bytes = match decrypt_connector_secret(&state.config.app_secret, "mhub:telegram", ct, nn)
    {
        Ok(b) => b,
        Err(e) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, &e),
    };
    let token = String::from_utf8_lossy(&tok_bytes).trim().to_string();
    let client = match TelegramBotClient::new(&token) {
        Ok(c) => c,
        Err(e) => return json_err(StatusCode::BAD_REQUEST, &e),
    };
    let (updates, next_offset) = match client.get_updates(plat.last_offset, 100).await {
        Ok(res) => res,
        Err(e) => return json_err(StatusCode::BAD_GATEWAY, &e),
    };
    if next_offset > plat.last_offset {
        let _ = state
            .db
            .update_mhub_platform_offset("telegram", next_offset)
            .await;
    }

    let salt = state.config.app_secret.as_bytes();
    let mut grouped: std::collections::BTreeMap<(String, String), Vec<(String, String, String)>> =
        std::collections::BTreeMap::new();
    for upd in &updates {
        if let Some(p) = parse_telegram_update(upd) {
            let safe_body = scrub_inline_phi(&p.body);
            let spk = pseudonymize_speaker(&p.sender, salt);
            let ts = moa_core::mhub::epoch_to_kst_iso(p.msg_ts);
            grouped
                .entry((p.room_id, p.room_name))
                .or_default()
                .push((ts, spk, safe_body));
        }
    }

    let mut docs = Vec::new();
    for ((cid, cname), entries) in grouped {
        let md = build_telegram_archive_markdown(&cname, &entries);
        let sha = compute_content_sha256(&md);
        let months = extract_period_months(&md);
        let (pmin, pmax) = period_bounds(&months);
        let topics = classify_topics(&md);
        docs.push(ParsedUploadDoc {
            canonical_key: format!("telegram_bot:{cid}:{}", &sha[..10]),
            source_system: "telegram_bot".to_string(),
            external_id: format!("tgbot_{cid}_{}", &sha[..10]),
            title: format!("텔레그램 동기화 — {cname}"),
            folder_trail: format!("수집기 / 텔레그램 봇 / {cname}"),
            file_ext: "md".to_string(),
            doc_genre: "meeting_log".to_string(),
            body_text: md,
            content_sha256: sha,
            table_headers: Vec::new(),
            table_rows: Vec::new(),
            covered_months: months,
            period_min: pmin,
            period_max: pmax,
            topic_tags: topics,
            meta_note: format!("메시지 {}건 동기화", entries.len()),
        });
    }

    match ingest_docs_zero_duplicate(&state, &sess, &dept, "telegram_bot", &docs, &[], 0).await {
        Ok((counts, run)) => no_store_json(
            StatusCode::OK,
            json!({ "ok": true, "updates_fetched": updates.len(), "counts": counts, "run": run }),
        ),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, &e),
    }
}

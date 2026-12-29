#![forbid(unsafe_code)]

use std::collections::HashSet;

use axum::extract::{Extension, Path, Query, State};
use axum::http::header::{
    CACHE_CONTROL, CONTENT_DISPOSITION, CONTENT_SECURITY_POLICY, CONTENT_TYPE,
};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use moa_core::atlas_connectors::{
    build_google_oauth_authorize_url, build_notion_oauth_authorize_url, exchange_google_oauth_code,
    exchange_notion_oauth_code, exchange_service_account_token, fetch_bigquery_processed_assets,
    fetch_google_document, fetch_google_presentation, fetch_google_spreadsheet, list_drive_files,
    parse_looker_snapshot_bytes, refresh_google_oauth_token, sync_notion_workspace,
    test_notion_connection, validate_oauth_redirect_uri, CollectedAsset, DEFAULT_MAX_BQ_SCAN_BYTES,
    GOOGLE_READONLY_SCOPES,
};
use moa_core::atlas_crypto::{
    decrypt_connector_secret, encrypt_connector_secret, generate_pkce_pair,
};
use moa_core::atlas_deliverables::{
    apply_gemini_dashboard_overlay, build_adaptive_insight_and_kakao, build_curated_dashboard_spec,
    build_custom_workbook_xlsx_bytes, build_rag_four_slide_html,
    build_rag_interactive_dashboard_html, build_rag_xlsx_bytes, format_krw_human,
    AtlasRagReportPayload, ReportFollowupEntry,
};
use moa_core::atlas_profiler::{
    classify_topics, extract_looker_studio_urls, extract_period_months, period_bounds,
    profile_2d_table, CANONICAL_TOPICS,
};
use moa_core::atlas_rag::{
    aggregate_cross_source_tables, apply_adaptive_rag_gemini_overlay,
    apply_workboard_gemini_overlay, build_adaptive_rag_blocks, build_workboard_deterministic,
    extract_embedded_gemini_key, extract_schedule_briefing, gemini_embed_batch,
    gemini_synthesize_dashboard_json, gemini_synthesize_grounded_insight, gemini_test_api_key,
    parse_atlas_query_intent, rank_hybrid_rrf, DeptDomainCard, RagCandidateBlock,
    ScheduleBriefing,
};
use moa_core::authz::{can_admin, can_community_write, ROLE_ADMIN, ROLE_GUEST, ROLE_MANAGER};
use moa_core::gemini::valid_gemini_key;
use moa_core::security::{csrf_token, random_hex_token, sha256_hex};
use moa_core::RequestContext;
use moa_db::atlas::{
    AtlasViewer, UpsertAtlasAssetInput, UpsertAtlasBlockInput, UpsertAtlasColumnInput,
};
use moa_db::audit::AuditInput;
use moa_db::models::UserRow;
use moa_web::html::escape_html;
use moa_web::shell::{render_module_shell, ModuleShellExtra, ShellModule, ShellOptions};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::middleware::{
    check_consent_gate, check_forced_gate, parse_design_prefs, redirect_found,
    require_gated_api_session, resolve_session_with_ip, sidebar_collapsed_from_headers,
};
use crate::router::{no_store_html, to_page_user, AppState};

const ATLAS_CSP: &str = "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self' data:; font-src 'self' data:; connect-src 'self'; manifest-src 'self'; object-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'";
const MAX_SNAPSHOT_DECODED_BYTES: usize = 10 * 1024 * 1024;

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

pub fn can_access_atlas(user: &UserRow) -> bool {
    user.role != ROLE_GUEST && can_community_write(&user.role)
}

pub fn can_toggle_reference_for(username: &str, is_acting: bool) -> bool {
    !is_acting && username == "pkdkak1"
}

fn parse_include_reference(raw: Option<&str>, user: &UserRow, is_acting: bool) -> bool {
    if !can_toggle_reference_for(&user.username, is_acting) {
        return false;
    }
    matches!(
        raw.map(str::trim),
        Some("1") | Some("true") | Some("yes")
    )
}

fn build_viewer(sess: &moa_db::auth::SessionUser, include_ref_param: Option<&str>) -> AtlasViewer {
    AtlasViewer {
        user_id: sess.user.id,
        is_admin: can_admin(&sess.user.role),
        team_id: sess.user.team_id,
        is_acting: sess.acting,
        include_reference: parse_include_reference(include_ref_param, &sess.user, sess.acting),
    }
}

pub fn is_valid_provider(p: &str) -> bool {
    matches!(
        p,
        "notion" | "google_oauth" | "google_sa" | "bigquery" | "looker_studio" | "gemini"
    )
}

pub fn is_valid_dept_code(code: &str) -> bool {
    !code.is_empty()
        && code.len() <= 48
        && code
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

pub fn csv_escape_cell(raw: &str) -> String {
    let trimmed_start = raw.trim_start();
    let formula_risk = matches!(
        trimmed_start.chars().next(),
        Some('=') | Some('+') | Some('-') | Some('@')
    );
    let safe = if formula_risk {
        format!("'{raw}")
    } else {
        raw.to_string()
    };
    if safe.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", safe.replace('"', "\"\""))
    } else {
        safe
    }
}

fn sha256_str(s: &str) -> String {
    let mut h = Sha256::new();
    h.update(s.as_bytes());
    hex::encode(h.finalize())
}

pub(crate) async fn write_atlas_audit(
    state: &AppState,
    ctx: &RequestContext,
    user: &UserRow,
    action: &str,
    target_type: Option<&str>,
    target_id: Option<i64>,
    target_name: Option<&str>,
    result: &str,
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
                reason: None,
                ip: ctx.client_ip.as_deref(),
                user_agent: ctx.user_agent.as_deref(),
                detail,
                summary,
            },
            &state.config.audit_log_file,
        )
        .await;
}

pub async fn atlas_root_redirect() -> Response {
    redirect_found("/atlas/")
}

pub async fn atlas_index_page(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let Some(sess) = resolve_session_with_ip(&state, &headers, ctx.client_ip.as_deref()).await
    else {
        return redirect_found("/tbox/login?to=/atlas/");
    };
    if let Some(blocked) = check_forced_gate(&state, &ctx, &sess, "GET /atlas/", true, false).await
    {
        return blocked;
    }
    if let Some(blocked) =
        check_consent_gate(&state, &ctx, &sess, "GET /atlas/", true, Some("/atlas/")).await
    {
        return blocked;
    }
    if !can_access_atlas(&sess.user) {
        return no_store_html(
            StatusCode::FORBIDDEN,
            "<!DOCTYPE html><html lang=\"ko\"><body><p>데이터 지도에 접근할 권한이 없습니다.</p><p><a href=\"/\">모아 홈으로</a></p></body></html>".to_string(),
        );
    }

    let csrf = csrf_token(&sess.session_id, &state.config.app_secret);
    let prefs = parse_design_prefs(&headers, sess.user.high_contrast);
    let sidebar_collapsed = sidebar_collapsed_from_headers(&headers);
    let team_name = match sess.user.team_id {
        Some(tid) if sess.acting => state.db.get_team_name(tid).await.ok().flatten(),
        _ => None,
    };
    let can_toggle_ref = can_toggle_reference_for(&sess.user.username, sess.acting);
    let opts = ShellOptions {
        title: "데이터 지도 · 부서 업무 · 멀티 수집",
        active_nav: "atlas",
        page_key: "atlas",
        msg_top: false,
        help_key: Some("atlas"),
        alerts_pwa: false,
        acting: sess.acting,
        real_role: &sess.real_role,
        acting_team_name: team_name.as_deref(),
        sidebar_collapsed,
    };
    let extra = ModuleShellExtra {
        module: ShellModule::Atlas,
        cafe_area: false,
        palette_ver: None,
        page_css: &["atlas.css", "atlas-dashboard.css", "atlas-workbook.css"],
        extra_defer_scripts: &["atlas-dashboard.js", "atlas.js"],
        page_kind: None,
        sidebar_projects: &[],
        sidebar_projects_more: false,
    };
    let body = format!(
        r##"<section id="atlas-app" class="atlas-app" data-csrf="{csrf}" data-user-id="{uid}" data-username="{uname}" data-user-role="{role}" data-can-toggle-reference="{can_ref}" aria-live="polite">
  <p class="help">데이터 지도를 불러오는 중입니다…</p>
</section>"##,
        csrf = escape_html(&csrf),
        uid = sess.user.id,
        uname = escape_html(&sess.user.username),
        role = escape_html(&sess.user.role),
        can_ref = if can_toggle_ref { "1" } else { "0" },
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
    res.headers_mut()
        .insert(CONTENT_SECURITY_POLICY, HeaderValue::from_static(ATLAS_CSP));
    res
}

#[derive(Deserialize)]
pub struct RefQuery {
    pub include_reference: Option<String>,
    pub dept: Option<String>,
    pub format: Option<String>,
}

pub async fn get_atlas_bootstrap(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Query(q): Query<RefQuery>,
) -> Response {
    let sess = match require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "GET /atlas/api/bootstrap",
        false,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    if !can_access_atlas(&sess.user) {
        return json_err(StatusCode::FORBIDDEN, "데이터 지도 권한이 없습니다");
    }

    let viewer = build_viewer(&sess, q.include_reference.as_deref());
    let can_toggle_ref = can_toggle_reference_for(&sess.user.username, sess.acting);
    let ref_count = if can_toggle_ref {
        state
            .db
            .count_user_reference_assets(sess.user.id)
            .await
            .unwrap_or(0)
    } else {
        0
    };

    let departments = match state.db.list_atlas_departments_overview(viewer).await {
        Ok(d) => d,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "부서 현황 조회 실패"),
    };
    let connections = state
        .db
        .list_atlas_connections(sess.user.id, can_admin(&sess.user.role))
        .await
        .unwrap_or_default();

    let mut total_assets = 0i64;
    let mut sheet_bq_assets = 0i64;
    let mut doc_slide_assets = 0i64;
    let mut looker_assets = 0i64;
    let mut reference_assets = 0i64;
    for d in &departments {
        total_assets += d.total_assets;
        sheet_bq_assets += d.sheet_bq_assets;
        doc_slide_assets += d.doc_slide_assets;
        looker_assets += d.looker_assets;
        reference_assets += d.reference_assets;
    }

    let google_oauth_ready = std::env::var("MOA_GCP_OAUTH_CLIENT_ID")
        .ok()
        .map(|s| !s.trim().is_empty())
        .unwrap_or(false);
    let notion_oauth_app = load_notion_oauth_app_resolved(&state).await;
    let notion_oauth_ready = notion_oauth_app.is_some();
    let notion_oauth_redirect_uri = notion_oauth_app
        .as_ref()
        .map(|a| a.redirect_uri.clone())
        .unwrap_or_else(|| default_notion_oauth_redirect_uri(&state));

    no_store_json(
        StatusCode::OK,
        json!({
            "user": {
                "id": sess.user.id,
                "username": sess.user.username,
                "display_name": sess.user.display_name,
                "role": sess.user.role,
                "is_admin": can_admin(&sess.user.role),
                "can_edit_dept": matches!(sess.user.role.as_str(), ROLE_ADMIN | ROLE_MANAGER),
            },
            "can_toggle_reference": can_toggle_ref,
            "include_reference": viewer.include_reference,
            "reference_total_count": ref_count,
            "google_oauth_ready": google_oauth_ready,
            "notion_oauth_ready": notion_oauth_ready,
            "notion_oauth_redirect_uri": notion_oauth_redirect_uri,
            "summary": {
                "total_assets": total_assets,
                "sheet_bq_assets": sheet_bq_assets,
                "doc_slide_assets": doc_slide_assets,
                "looker_assets": looker_assets,
                "reference_assets": reference_assets,
            },
            "topics": CANONICAL_TOPICS.iter().map(|(k, l)| json!({ "key": k, "label": l })).collect::<Vec<_>>(),
            "departments": departments,
            "connections": connections,
        }),
    )
}

pub async fn get_atlas_departments(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Query(q): Query<RefQuery>,
) -> Response {
    let sess = match require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "GET /atlas/api/departments",
        false,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    if !can_access_atlas(&sess.user) {
        return json_err(StatusCode::FORBIDDEN, "권한이 없습니다");
    }
    let viewer = build_viewer(&sess, q.include_reference.as_deref());
    match state.db.list_atlas_departments_overview(viewer).await {
        Ok(departments) => no_store_json(StatusCode::OK, json!({ "departments": departments })),
        Err(_) => json_err(StatusCode::INTERNAL_SERVER_ERROR, "부서 현황 조회 실패"),
    }
}

#[derive(Deserialize)]
pub struct DeptPatchBody {
    pub mission_summary: Option<String>,
    pub past_work_summary: Option<String>,
    pub current_focus_summary: Option<String>,
}

pub async fn patch_atlas_department(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Path(code): Path<String>,
    Json(body): Json<DeptPatchBody>,
) -> Response {
    let sess = match require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "PATCH /atlas/api/departments/{code}",
        true,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    if !matches!(sess.user.role.as_str(), ROLE_ADMIN | ROLE_MANAGER) {
        return json_err(StatusCode::FORBIDDEN, "관리자 또는 팀장만 부서 요약을 수정할 수 있습니다");
    }
    if !is_valid_dept_code(&code) {
        return json_err(StatusCode::BAD_REQUEST, "올바르지 않은 부서 코드입니다");
    }
    let mission = body.mission_summary.as_deref().unwrap_or("").trim();
    let past = body.past_work_summary.as_deref().unwrap_or("").trim();
    let current = body.current_focus_summary.as_deref().unwrap_or("").trim();
    if mission.chars().count() > 1000 || past.chars().count() > 1000 || current.chars().count() > 1000
    {
        return json_err(StatusCode::BAD_REQUEST, "요약은 각 1000자 이하여야 합니다");
    }

    match state
        .db
        .update_atlas_department_summary(&code, mission, past, current)
        .await
    {
        Ok(true) => {
            write_atlas_audit(
                &state,
                &ctx,
                &sess.user,
                "atlas.dept.update",
                Some("atlas_department"),
                None,
                Some(&code),
                "allow",
                None,
                &format!("부서 업무 요약 수정: {code}"),
            )
            .await;
            no_store_json(StatusCode::OK, json!({ "ok": true }))
        }
        Ok(false) => json_err(StatusCode::NOT_FOUND, "부서를 찾을 수 없습니다"),
        Err(_) => json_err(StatusCode::INTERNAL_SERVER_ERROR, "부서 수정 실패"),
    }
}

#[derive(Deserialize)]
pub struct CoverageQuery {
    pub include_reference: Option<String>,
    pub dept: Option<String>,
    pub year: Option<String>,
}

pub async fn get_atlas_coverage(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Query(q): Query<CoverageQuery>,
) -> Response {
    let sess = match require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "GET /atlas/api/coverage",
        false,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    if !can_access_atlas(&sess.user) {
        return json_err(StatusCode::FORBIDDEN, "권한이 없습니다");
    }
    let viewer = build_viewer(&sess, q.include_reference.as_deref());
    let years: Vec<u32> = match q.year.as_deref().map(str::trim) {
        Some("2024") => vec![2024],
        Some("2025") => vec![2025],
        Some("2026") => vec![2026],
        _ => vec![2024, 2025, 2026],
    };
    let mut months = Vec::with_capacity(years.len() * 12);
    for y in years {
        for m in 1..=12 {
            months.push(format!("{y:04}-{m:02}"));
        }
    }

    match state
        .db
        .get_atlas_coverage_matrix(viewer, &months, q.dept.as_deref())
        .await
    {
        Ok(rows) => no_store_json(
            StatusCode::OK,
            json!({
                "months": months,
                "rows": rows,
                "include_reference": viewer.include_reference,
            }),
        ),
        Err(_) => json_err(StatusCode::INTERNAL_SERVER_ERROR, "커버리지 집계 실패"),
    }
}

#[derive(Deserialize)]
pub struct AssetSearchQuery {
    pub include_reference: Option<String>,
    pub q: Option<String>,
    pub dept: Option<String>,
    pub source: Option<String>,
    pub topic: Option<String>,
    pub month: Option<String>,
    pub limit: Option<i64>,
    pub offset: Option<i64>,
}

pub async fn get_atlas_assets(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Query(q): Query<AssetSearchQuery>,
) -> Response {
    let sess = match require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "GET /atlas/api/assets",
        false,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    if !can_access_atlas(&sess.user) {
        return json_err(StatusCode::FORBIDDEN, "권한이 없습니다");
    }
    let viewer = build_viewer(&sess, q.include_reference.as_deref());
    let limit = q.limit.unwrap_or(40).clamp(1, 200);
    let offset = q.offset.unwrap_or(0).max(0);
    match state
        .db
        .search_atlas_assets(
            viewer,
            q.q.as_deref(),
            q.dept.as_deref(),
            q.source.as_deref(),
            q.topic.as_deref(),
            q.month.as_deref(),
            limit,
            offset,
        )
        .await
    {
        Ok((items, total)) => no_store_json(
            StatusCode::OK,
            json!({
                "items": items,
                "total": total,
                "limit": limit,
                "offset": offset,
                "include_reference": viewer.include_reference,
            }),
        ),
        Err(_) => json_err(StatusCode::INTERNAL_SERVER_ERROR, "자산 검색 실패"),
    }
}

pub async fn get_atlas_asset_detail(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Path(id_str): Path<String>,
    Query(q): Query<RefQuery>,
) -> Response {
    let sess = match require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "GET /atlas/api/assets/{id}",
        false,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    if !can_access_atlas(&sess.user) {
        return json_err(StatusCode::FORBIDDEN, "권한이 없습니다");
    }
    let Ok(public_id) = Uuid::parse_str(id_str.trim()) else {
        return json_err(StatusCode::BAD_REQUEST, "올바르지 않은 자산 ID입니다");
    };
    let viewer = build_viewer(&sess, q.include_reference.as_deref());
    match state.db.get_atlas_asset_detail(viewer, public_id).await {
        Ok(Some((asset, columns, blocks, lineage))) => no_store_json(
            StatusCode::OK,
            json!({
                "asset": asset,
                "columns": columns,
                "blocks": blocks,
                "lineage": lineage,
            }),
        ),
        Ok(None) => json_err(StatusCode::NOT_FOUND, "자산을 찾을 수 없거나 열람 권한이 없습니다"),
        Err(_) => json_err(StatusCode::INTERNAL_SERVER_ERROR, "자산 상세 조회 실패"),
    }
}

fn can_edit_atlas_asset(sess: &moa_db::auth::SessionUser, owner_user_id: i64, is_reference: bool) -> bool {
    if sess.acting {
        return false;
    }
    if is_reference {
        return sess.user.id == owner_user_id;
    }
    can_admin(&sess.user.role) || sess.user.id == owner_user_id
}

fn blocks_to_default_workbook(asset: &moa_db::atlas::AtlasAssetSummary, blocks: &[moa_db::atlas::AtlasBlockRow]) -> Value {
    let mut sheets = Vec::new();
    for (idx, blk) in blocks.iter().take(20).enumerate() {
        let mut matrix: Vec<Vec<String>> = Vec::new();
        if let Some(hdrs) = blk.headers_json.as_array() {
            let hrow: Vec<String> = hdrs
                .iter()
                .map(|v| match v {
                    Value::String(s) => s.clone(),
                    Value::Number(n) => n.to_string(),
                    Value::Bool(b) => b.to_string(),
                    _ => String::new(),
                })
                .collect();
            if hrow.iter().any(|s| !s.trim().is_empty()) {
                matrix.push(hrow);
            }
        }
        if let Some(rows) = blk.rows_json.as_array() {
            for r in rows.iter().take(1500) {
                if let Some(cells) = r.as_array() {
                    matrix.push(
                        cells
                            .iter()
                            .take(100)
                            .map(|c| match c {
                                Value::String(s) => s.clone(),
                                Value::Number(n) => n.to_string(),
                                Value::Bool(b) => b.to_string(),
                                _ => String::new(),
                            })
                            .collect(),
                    );
                }
            }
        }
        if matrix.is_empty() {
            // Try parsing markdown pipe table lines from plain_text
            let mut pipe_rows: Vec<Vec<String>> = Vec::new();
            for line in blk.plain_text.lines() {
                let t = line.trim();
                if t.starts_with('|') && t.ends_with('|') && t.len() > 2 {
                    let parts: Vec<String> = t
                        .trim_matches('|')
                        .split('|')
                        .map(|s| s.trim().to_string())
                        .collect();
                    let is_sep = parts.iter().all(|p| p.chars().all(|c| c == '-' || c == ':' || c == ' '));
                    if !is_sep && !parts.is_empty() {
                        pipe_rows.push(parts);
                    }
                }
            }
            if !pipe_rows.is_empty() {
                matrix = pipe_rows;
            }
        }
        if matrix.is_empty() {
            continue;
        }
        let max_cols = matrix.iter().map(|r| r.len()).max().unwrap_or(1).max(1);
        let mut raw_nums = serde_json::Map::new();
        let mut styles = serde_json::Map::new();
        for (r_idx, row) in matrix.iter_mut().enumerate() {
            while row.len() < max_cols {
                row.push(String::new());
            }
            for (c_idx, cell) in row.iter().enumerate() {
                if r_idx == 0 {
                    styles.insert(format!("{r_idx},{c_idx}"), json!("wb-st-b wb-st-bg-subtle"));
                    continue;
                }
                let cleaned = cell.trim().trim_start_matches('₩').replace(',', "");
                if !cleaned.is_empty() {
                    if let Ok(nv) = cleaned.parse::<f64>() {
                        if nv.is_finite() {
                            raw_nums.insert(format!("{r_idx},{c_idx}"), json!(nv));
                            styles.insert(format!("{r_idx},{c_idx}"), json!("wb-st-ar"));
                        }
                    }
                }
            }
        }
        let sname = if !blk.location_label.trim().is_empty() {
            blk.location_label.trim().chars().take(28).collect::<String>()
        } else if !blk.block_title.trim().is_empty() {
            blk.block_title.trim().chars().take(28).collect::<String>()
        } else {
            format!("시트{}", idx + 1)
        };
        sheets.push(json!({
            "name": sname,
            "rows": matrix,
            "formulas": {},
            "raw_nums": Value::Object(raw_nums),
            "styles": Value::Object(styles),
            "num_fmts": {},
            "col_widths": {},
            "row_heights": {},
            "merges": [],
            "freeze_rows": 1,
            "freeze_cols": 0
        }));
    }
    if sheets.is_empty() {
        sheets.push(json!({
            "name": asset.title.chars().take(24).collect::<String>(),
            "rows": [
                ["항목", "내용", "금액 / 수치", "비고"],
                ["", "", "", ""],
                ["", "", "", ""],
                ["", "", "", ""],
                ["합계", "", "=SUM(C2:C4)", ""]
            ],
            "formulas": { "4,2": "=SUM(C2:C4)" },
            "raw_nums": {},
            "styles": {
                "0,0": "wb-st-b wb-st-bg-subtle",
                "0,1": "wb-st-b wb-st-bg-subtle",
                "0,2": "wb-st-b wb-st-bg-subtle",
                "0,3": "wb-st-b wb-st-bg-subtle",
                "4,0": "wb-st-b wb-st-bt",
                "4,2": "wb-st-b wb-st-ar wb-st-bt"
            },
            "num_fmts": {},
            "col_widths": {},
            "row_heights": {},
            "merges": [],
            "freeze_rows": 1,
            "freeze_cols": 0
        }));
    }
    json!({ "sheets": sheets })
}

pub async fn get_atlas_asset_editor(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Path(id_str): Path<String>,
    Query(q): Query<RefQuery>,
) -> Response {
    let sess = match require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "GET /atlas/api/assets/{id}/editor",
        false,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    if !can_access_atlas(&sess.user) {
        return json_err(StatusCode::FORBIDDEN, "권한이 없습니다");
    }
    let Ok(public_id) = Uuid::parse_str(id_str.trim()) else {
        return json_err(StatusCode::BAD_REQUEST, "올바르지 않은 자산 ID입니다");
    };
    let viewer = build_viewer(&sess, q.include_reference.as_deref());
    let Ok(Some((asset, _cols, blocks, _lin))) =
        state.db.get_atlas_asset_detail(viewer, public_id).await
    else {
        return json_err(StatusCode::NOT_FOUND, "자산을 찾을 수 없거나 열람 권한이 없습니다");
    };

    let (saved_payload, editor_version) = state
        .db
        .get_atlas_asset_editor_meta(asset.id)
        .await
        .unwrap_or((None, 1));

    let has_saved_sheets = saved_payload
        .as_ref()
        .and_then(|v| v.get("sheets"))
        .and_then(|v| v.as_array())
        .is_some_and(|a| !a.is_empty());
    let is_tabular_source = matches!(
        asset.source_system.as_str(),
        "google_sheets" | "bigquery_table" | "bigquery_view" | "bigquery_query" | "notion_db"
    ) || matches!(asset.file_ext.as_str(), "xlsx" | "xls" | "csv" | "tsv")
        || blocks.iter().any(|b| {
            b.rows_json
                .as_array()
                .is_some_and(|a| !a.is_empty())
        });

    let workbook = if has_saved_sheets {
        saved_payload.unwrap_or_else(|| blocks_to_default_workbook(&asset, &blocks))
    } else {
        blocks_to_default_workbook(&asset, &blocks)
    };
    let body_markdown = blocks
        .iter()
        .map(|b| b.plain_text.as_str())
        .filter(|s| !s.trim().is_empty())
        .collect::<Vec<_>>()
        .join("\n\n---\n\n");

    let editor_kind = if has_saved_sheets || is_tabular_source {
        "workbook"
    } else {
        "document"
    };
    let can_edit = can_edit_atlas_asset(&sess, asset.owner_user_id, asset.is_reference_archive);

    no_store_json(
        StatusCode::OK,
        json!({
            "asset": asset,
            "editor_kind": editor_kind,
            "can_edit": can_edit,
            "editor_version": editor_version,
            "workbook": workbook,
            "document": {
                "title": asset.title,
                "summary": asset.summary,
                "body_markdown": body_markdown,
            },
        }),
    )
}

#[derive(Deserialize)]
pub struct SaveWorkbookBody {
    pub title: Option<String>,
    pub change_note: Option<String>,
    pub workbook: Value,
    pub include_reference: Option<bool>,
}

pub async fn put_atlas_asset_workbook(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Path(id_str): Path<String>,
    Json(body): Json<SaveWorkbookBody>,
) -> Response {
    let sess = match require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "PUT /atlas/api/assets/{id}/workbook",
        true,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    if !can_access_atlas(&sess.user) || sess.acting {
        return json_err(StatusCode::FORBIDDEN, "편집 권한이 없습니다");
    }
    let Ok(public_id) = Uuid::parse_str(id_str.trim()) else {
        return json_err(StatusCode::BAD_REQUEST, "올바르지 않은 자산 ID입니다");
    };
    let inc_ref_str = if body.include_reference.unwrap_or(false) {
        Some("1")
    } else {
        None
    };
    let viewer = build_viewer(&sess, inc_ref_str);
    let Ok(Some((asset, _cols, _blocks, _lin))) =
        state.db.get_atlas_asset_detail(viewer, public_id).await
    else {
        return json_err(StatusCode::NOT_FOUND, "자산을 찾을 수 없거나 접근 권한이 없습니다");
    };
    if !can_edit_atlas_asset(&sess, asset.owner_user_id, asset.is_reference_archive) {
        return json_err(StatusCode::FORBIDDEN, "이 자산의 소유자 또는 관리자만 편집할 수 있습니다");
    }

    let raw_json_str = body.workbook.to_string();
    if raw_json_str.len() > 8 * 1024 * 1024 {
        return json_err(StatusCode::PAYLOAD_TOO_LARGE, "워크북 크기가 8MB를 초과했습니다");
    }
    let Some(sheets) = body.workbook.get("sheets").and_then(|v| v.as_array()) else {
        return json_err(StatusCode::BAD_REQUEST, "workbook.sheets 배열이 필요합니다");
    };
    if sheets.is_empty() || sheets.len() > 30 {
        return json_err(StatusCode::BAD_REQUEST, "시트는 1~30개까지만 저장할 수 있습니다");
    }

    let next_title = body
        .title
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&asset.title)
        .chars()
        .take(200)
        .collect::<String>();

    struct OwnedCol {
        sheet: String,
        ord: i32,
        name: String,
        metric: String,
        dtype: String,
        unit: String,
        samples: Value,
    }
    struct OwnedBlk {
        idx: i32,
        title: String,
        loc: String,
        headers: Value,
        rows: Value,
        plain: String,
        months: Vec<String>,
        topics: Vec<String>,
        row_cnt: i32,
        sha: String,
    }

    let mut owned_cols: Vec<OwnedCol> = Vec::new();
    let mut owned_blks: Vec<OwnedBlk> = Vec::new();
    let mut sheet_names: Vec<String> = Vec::new();
    let mut all_text = String::new();
    let mut total_rows: i32 = 0;

    for (s_idx, sh) in sheets.iter().enumerate() {
        let sname = sh
            .get("name")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.chars().take(40).collect::<String>())
            .unwrap_or_else(|| format!("Sheet{}", s_idx + 1));
        sheet_names.push(sname.clone());

        let rows_arr = sh
            .get("rows")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        if rows_arr.len() > 5000 {
            return json_err(StatusCode::BAD_REQUEST, "시트당 최대 5,000행까지 저장할 수 있습니다");
        }
        let mut matrix: Vec<Vec<String>> = Vec::with_capacity(rows_arr.len());
        for rv in &rows_arr {
            if let Some(ca) = rv.as_array() {
                if ca.len() > 200 {
                    return json_err(StatusCode::BAD_REQUEST, "시트당 최대 200열까지 저장할 수 있습니다");
                }
                matrix.push(
                    ca.iter()
                        .map(|c| match c {
                            Value::String(s) => s.clone(),
                            Value::Number(n) => n.to_string(),
                            Value::Bool(b) => b.to_string(),
                            _ => String::new(),
                        })
                        .collect(),
                );
            }
        }
        let profiled = profile_2d_table(&sname, &matrix);
        for (c_ord, c) in profiled.columns.into_iter().enumerate() {
            owned_cols.push(OwnedCol {
                sheet: sname.clone(),
                ord: c_ord as i32,
                name: c.col_name,
                metric: c.normalized_metric,
                dtype: c.data_type,
                unit: c.unit_hint,
                samples: json!(c.sample_values),
            });
        }
        let hdr_row = matrix.first().cloned().unwrap_or_default();
        let data_rows: Vec<Vec<String>> = if matrix.len() > 1 {
            matrix[1..].to_vec()
        } else {
            Vec::new()
        };
        let rcnt = data_rows.len() as i32;
        total_rows += rcnt;

        let mut plain_lines = Vec::new();
        if !hdr_row.is_empty() {
            plain_lines.push(format!("| {} |", hdr_row.join(" | ")));
            plain_lines.push(format!("| {} |", vec!["---"; hdr_row.len()].join(" | ")));
        }
        for dr in data_rows.iter().take(300) {
            if dr.iter().any(|c| !c.trim().is_empty()) {
                plain_lines.push(format!("| {} |", dr.join(" | ")));
            }
        }
        let plain = plain_lines.join("\n");
        let b_months = extract_period_months(&plain);
        let b_topics = classify_topics(&format!("{next_title}\n{sname}\n{plain}"));
        let mut h = Sha256::new();
        h.update(plain.as_bytes());
        let b_sha = format!("{:x}", h.finalize());

        all_text.push_str(&sname);
        all_text.push('\n');
        all_text.push_str(&plain);
        all_text.push('\n');

        owned_blks.push(OwnedBlk {
            idx: s_idx as i32,
            title: sname.clone(),
            loc: sname,
            headers: json!(hdr_row),
            rows: json!(data_rows),
            plain,
            months: b_months,
            topics: b_topics,
            row_cnt: rcnt,
            sha: b_sha,
        });
    }

    let combined = format!("{next_title}\n{all_text}");
    let months = extract_period_months(&combined);
    let (pmin, pmax) = period_bounds(&months);
    let topics = classify_topics(&combined);
    let summary = format!(
        "웹 엑셀 편집 시트 {}개 · {}행{}",
        sheet_names.len(),
        total_rows,
        body.change_note
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|n| format!(" · {n}"))
            .unwrap_or_default()
    );
    let mut sha = Sha256::new();
    sha.update(raw_json_str.as_bytes());
    let content_sha = format!("{:x}", sha.finalize());

    let col_inputs: Vec<UpsertAtlasColumnInput<'_>> = owned_cols
        .iter()
        .map(|c| UpsertAtlasColumnInput {
            sheet_or_section: &c.sheet,
            col_ordinal: c.ord,
            col_name: &c.name,
            normalized_metric: &c.metric,
            data_type: &c.dtype,
            unit_hint: &c.unit,
            sample_values: &c.samples,
        })
        .collect();
    let blk_inputs: Vec<UpsertAtlasBlockInput<'_>> = owned_blks
        .iter()
        .map(|b| UpsertAtlasBlockInput {
            block_index: b.idx,
            block_kind: "sheet_table",
            block_title: &b.title,
            location_label: &b.loc,
            headers_json: &b.headers,
            rows_json: &b.rows,
            plain_text: &b.plain,
            period_months: &b.months,
            topic_tags: &b.topics,
            row_count: b.row_cnt,
            block_sha256: &b.sha,
        })
        .collect();

    match state
        .db
        .save_atlas_asset_editor_update(
            asset.id,
            &next_title,
            &summary,
            Some(&body.workbook),
            &pmin,
            &pmax,
            &months,
            &topics,
            &sheet_names,
            total_rows,
            blk_inputs.len() as i32,
            raw_json_str.len() as i64,
            &content_sha,
            &col_inputs,
            &blk_inputs,
        )
        .await
    {
        Ok(ver) => {
            write_atlas_audit(
                &state,
                &ctx,
                &sess.user,
                "atlas.editor.save_workbook",
                Some("atlas_asset"),
                Some(asset.id),
                Some(&next_title),
                "allow",
                Some(&json!({ "version_no": ver, "sheets": sheet_names.len(), "rows": total_rows })),
                &format!("웹 엑셀 편집 저장: {next_title} (v{ver})"),
            )
            .await;
            no_store_json(
                StatusCode::OK,
                json!({
                    "ok": true,
                    "version_no": ver,
                    "title": next_title,
                    "sheet_count": sheet_names.len(),
                    "row_count": total_rows,
                }),
            )
        }
        Err(_) => json_err(StatusCode::INTERNAL_SERVER_ERROR, "워크북 저장 실패"),
    }
}

#[derive(Deserialize)]
pub struct SaveDocumentBody {
    pub title: String,
    pub body_markdown: String,
    pub change_note: Option<String>,
    pub include_reference: Option<bool>,
}

pub async fn put_atlas_asset_document(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Path(id_str): Path<String>,
    Json(body): Json<SaveDocumentBody>,
) -> Response {
    let sess = match require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "PUT /atlas/api/assets/{id}/document",
        true,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    if !can_access_atlas(&sess.user) || sess.acting {
        return json_err(StatusCode::FORBIDDEN, "편집 권한이 없습니다");
    }
    let Ok(public_id) = Uuid::parse_str(id_str.trim()) else {
        return json_err(StatusCode::BAD_REQUEST, "올바르지 않은 자산 ID입니다");
    };
    let inc_ref_str = if body.include_reference.unwrap_or(false) {
        Some("1")
    } else {
        None
    };
    let viewer = build_viewer(&sess, inc_ref_str);
    let Ok(Some((asset, _cols, _blocks, _lin))) =
        state.db.get_atlas_asset_detail(viewer, public_id).await
    else {
        return json_err(StatusCode::NOT_FOUND, "자산을 찾을 수 없거나 접근 권한이 없습니다");
    };
    if !can_edit_atlas_asset(&sess, asset.owner_user_id, asset.is_reference_archive) {
        return json_err(StatusCode::FORBIDDEN, "이 자산의 소유자 또는 관리자만 편집할 수 있습니다");
    }

    let next_title = body.title.trim();
    if next_title.is_empty() || next_title.chars().count() > 200 {
        return json_err(StatusCode::BAD_REQUEST, "문서 제목은 1~200자여야 합니다");
    }
    if body.body_markdown.len() > 2 * 1024 * 1024 {
        return json_err(StatusCode::PAYLOAD_TOO_LARGE, "문서 본문이 2MB를 초과했습니다");
    }

    let combined = format!("{next_title}\n{}", body.body_markdown);
    let months = extract_period_months(&combined);
    let (pmin, pmax) = period_bounds(&months);
    let topics = classify_topics(&combined);
    let summary: String = body
        .body_markdown
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(180)
        .collect();
    let mut sha = Sha256::new();
    sha.update(body.body_markdown.as_bytes());
    let content_sha = format!("{:x}", sha.finalize());

    let empty_arr = json!([]);
    let blk = UpsertAtlasBlockInput {
        block_index: 0,
        block_kind: "doc_body",
        block_title: next_title,
        location_label: "본문",
        headers_json: &empty_arr,
        rows_json: &empty_arr,
        plain_text: &body.body_markdown,
        period_months: &months,
        topic_tags: &topics,
        row_count: 0,
        block_sha256: &content_sha,
    };

    match state
        .db
        .save_atlas_asset_editor_update(
            asset.id,
            next_title,
            &summary,
            None,
            &pmin,
            &pmax,
            &months,
            &topics,
            &[],
            0,
            1,
            body.body_markdown.len() as i64,
            &content_sha,
            &[],
            &[blk],
        )
        .await
    {
        Ok(ver) => {
            write_atlas_audit(
                &state,
                &ctx,
                &sess.user,
                "atlas.editor.save_document",
                Some("atlas_asset"),
                Some(asset.id),
                Some(next_title),
                "allow",
                Some(&json!({ "version_no": ver, "note": body.change_note.as_deref().unwrap_or("") })),
                &format!("문서 편집 저장: {next_title} (v{ver})"),
            )
            .await;
            no_store_json(
                StatusCode::OK,
                json!({ "ok": true, "version_no": ver, "title": next_title }),
            )
        }
        Err(_) => json_err(StatusCode::INTERNAL_SERVER_ERROR, "문서 저장 실패"),
    }
}

#[derive(Deserialize)]
pub struct CreateAtlasEditorAssetBody {
    pub title: String,
    pub dept_code: Option<String>,
    pub visibility: Option<String>,
}

pub async fn post_atlas_new_workbook(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Json(body): Json<CreateAtlasEditorAssetBody>,
) -> Response {
    let sess = match require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "POST /atlas/api/assets/new-workbook",
        true,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    if !can_access_atlas(&sess.user) || sess.acting {
        return json_err(StatusCode::FORBIDDEN, "생성 권한이 없습니다");
    }
    let title = body.title.trim();
    if title.is_empty() || title.chars().count() > 160 {
        return json_err(StatusCode::BAD_REQUEST, "시트 제목은 1~160자여야 합니다");
    }
    let dept = body.dept_code.as_deref().unwrap_or("strategy").trim();
    if !is_valid_dept_code(dept) {
        return json_err(StatusCode::BAD_REQUEST, "올바르지 않은 부서 코드입니다");
    }
    let vis = match body.visibility.as_deref().unwrap_or("company").trim() {
        "company" | "team" | "private" => body.visibility.as_deref().unwrap_or("company").trim(),
        _ => "company",
    };

    let ext_id = format!("wb_{}", Uuid::new_v4().simple());
    let init_wb = json!({
        "sheets": [
            {
                "name": "집계표",
                "rows": [
                    ["연월", "구분 / 항목", "금액(원)", "비고"],
                    ["2026-01", "예시 항목 1", "1000000", ""],
                    ["2026-02", "예시 항목 2", "1500000", ""],
                    ["합계", "", "=SUM(C2:C3)", "자동 수식"]
                ],
                "formulas": { "3,2": "=SUM(C2:C3)" },
                "raw_nums": { "1,2": 1000000, "2,2": 1500000, "3,2": 2500000 },
                "styles": {
                    "0,0": "wb-st-b wb-st-bg-subtle",
                    "0,1": "wb-st-b wb-st-bg-subtle",
                    "0,2": "wb-st-b wb-st-bg-subtle wb-st-ar",
                    "0,3": "wb-st-b wb-st-bg-subtle",
                    "1,2": "wb-st-ar",
                    "2,2": "wb-st-ar",
                    "3,0": "wb-st-b wb-st-bt",
                    "3,2": "wb-st-b wb-st-ar wb-st-bt wb-st-bg-green"
                },
                "num_fmts": { "1,2": "int", "2,2": "int", "3,2": "int" },
                "col_widths": {},
                "row_heights": {},
                "merges": [],
                "freeze_rows": 1,
                "freeze_cols": 0
            }
        ]
    });
    let wb_str = init_wb.to_string();
    let mut sha = Sha256::new();
    sha.update(wb_str.as_bytes());
    let sha_hex = format!("{:x}", sha.finalize());

    let hdrs = json!(["연월", "구분 / 항목", "금액(원)", "비고"]);
    let rows = json!([["2026-01", "예시 항목 1", "1000000", ""], ["2026-02", "예시 항목 2", "1500000", ""]]);
    let months = vec!["2026-01".to_string(), "2026-02".to_string()];
    let topics = classify_topics(title);
    let sheet_names = vec!["집계표".to_string()];
    let sens = json!({});

    let a_in = UpsertAtlasAssetInput {
        connection_id: None,
        source_system: "collector_manual",
        external_id: &ext_id,
        external_url: "",
        folder_trail: "MOA 웹 엑셀",
        title,
        summary: "MOA 웹 엑셀로 생성된 편집 가능 워크북",
        dept_code: dept,
        doc_genre: "kpi_ledger",
        work_status: "active",
        is_reference_archive: false,
        owner_user_id: sess.user.id,
        team_id: sess.user.team_id,
        visibility: vis,
        sensitivity_flags: &sens,
        period_min: "2026-01",
        period_max: "2026-02",
        covered_months: &months,
        topic_tags: &topics,
        sheet_or_tab_names: &sheet_names,
        row_count: 2,
        block_count: 1,
        byte_size: wb_str.len() as i64,
        file_ext: "xlsx",
        content_sha256: &sha_hex,
    };
    let b_in = UpsertAtlasBlockInput {
        block_index: 0,
        block_kind: "sheet_table",
        block_title: "집계표",
        location_label: "집계표",
        headers_json: &hdrs,
        rows_json: &rows,
        plain_text: "| 연월 | 구분 / 항목 | 금액(원) | 비고 |\n| --- | --- | --- | --- |\n| 2026-01 | 예시 항목 1 | 1000000 | |",
        period_months: &months,
        topic_tags: &topics,
        row_count: 2,
        block_sha256: &sha_hex,
    };

    let b_in_slice = [b_in];
    let Ok(asset_id) = state
        .db
        .upsert_atlas_asset_with_children(&a_in, &[], &b_in_slice)
        .await
    else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "새 웹 엑셀 생성 실패");
    };
    let _ = state
        .db
        .save_atlas_asset_editor_update(
            asset_id,
            title,
            "MOA 웹 엑셀로 생성된 편집 가능 워크북",
            Some(&init_wb),
            "2026-01",
            "2026-02",
            &months,
            &topics,
            &sheet_names,
            2,
            1,
            wb_str.len() as i64,
            &sha_hex,
            &[],
            &b_in_slice,
        )
        .await;

    let pub_id = state
        .db
        .get_atlas_asset_public_id(asset_id)
        .await
        .ok()
        .flatten();
    no_store_json(
        StatusCode::CREATED,
        json!({ "ok": true, "public_id": pub_id, "title": title }),
    )
}

pub async fn post_atlas_new_document(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Json(body): Json<CreateAtlasEditorAssetBody>,
) -> Response {
    let sess = match require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "POST /atlas/api/assets/new-document",
        true,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    if !can_access_atlas(&sess.user) || sess.acting {
        return json_err(StatusCode::FORBIDDEN, "생성 권한이 없습니다");
    }
    let title = body.title.trim();
    if title.is_empty() || title.chars().count() > 160 {
        return json_err(StatusCode::BAD_REQUEST, "문서 제목은 1~160자여야 합니다");
    }
    let dept = body.dept_code.as_deref().unwrap_or("strategy").trim();
    if !is_valid_dept_code(dept) {
        return json_err(StatusCode::BAD_REQUEST, "올바르지 않은 부서 코드입니다");
    }
    let vis = match body.visibility.as_deref().unwrap_or("company").trim() {
        "company" | "team" | "private" => body.visibility.as_deref().unwrap_or("company").trim(),
        _ => "company",
    };

    let ext_id = format!("doc_{}", Uuid::new_v4().simple());
    let init_md = format!("# {title}\n\n## 핵심 요약\n- 내용을 입력하세요.\n");
    let mut sha = Sha256::new();
    sha.update(init_md.as_bytes());
    let sha_hex = format!("{:x}", sha.finalize());
    let topics = classify_topics(title);
    let empty_arr = json!([]);
    let sens = json!({});

    let a_in = UpsertAtlasAssetInput {
        connection_id: None,
        source_system: "collector_manual",
        external_id: &ext_id,
        external_url: "",
        folder_trail: "MOA 웹 문서",
        title,
        summary: "MOA 데이터 지도에서 생성된 편집 가능 문서",
        dept_code: dept,
        doc_genre: "meeting_handover",
        work_status: "active",
        is_reference_archive: false,
        owner_user_id: sess.user.id,
        team_id: sess.user.team_id,
        visibility: vis,
        sensitivity_flags: &sens,
        period_min: "",
        period_max: "",
        covered_months: &[],
        topic_tags: &topics,
        sheet_or_tab_names: &[],
        row_count: 0,
        block_count: 1,
        byte_size: init_md.len() as i64,
        file_ext: "md",
        content_sha256: &sha_hex,
    };
    let b_in = UpsertAtlasBlockInput {
        block_index: 0,
        block_kind: "doc_body",
        block_title: title,
        location_label: "본문",
        headers_json: &empty_arr,
        rows_json: &empty_arr,
        plain_text: &init_md,
        period_months: &[],
        topic_tags: &topics,
        row_count: 0,
        block_sha256: &sha_hex,
    };

    let Ok(asset_id) = state
        .db
        .upsert_atlas_asset_with_children(&a_in, &[], &[b_in])
        .await
    else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "새 문서 생성 실패");
    };
    let pub_id = state
        .db
        .get_atlas_asset_public_id(asset_id)
        .await
        .ok()
        .flatten();
    no_store_json(
        StatusCode::CREATED,
        json!({ "ok": true, "public_id": pub_id, "title": title }),
    )
}

pub async fn get_atlas_asset_export_xlsx(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Path(id_str): Path<String>,
    Query(q): Query<RefQuery>,
) -> Response {
    let sess = match require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "GET /atlas/api/assets/{id}/export-xlsx",
        false,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    if !can_access_atlas(&sess.user) {
        return json_err(StatusCode::FORBIDDEN, "권한이 없습니다");
    }
    let Ok(public_id) = Uuid::parse_str(id_str.trim()) else {
        return json_err(StatusCode::BAD_REQUEST, "올바르지 않은 자산 ID입니다");
    };
    let viewer = build_viewer(&sess, q.include_reference.as_deref());
    let Ok(Some((asset, _cols, blocks, _lin))) =
        state.db.get_atlas_asset_detail(viewer, public_id).await
    else {
        return json_err(StatusCode::NOT_FOUND, "자산을 찾을 수 없습니다");
    };
    let (saved_payload, _) = state
        .db
        .get_atlas_asset_editor_meta(asset.id)
        .await
        .unwrap_or((None, 1));
    let workbook = saved_payload
        .filter(|v| v.get("sheets").and_then(|s| s.as_array()).is_some_and(|a| !a.is_empty()))
        .unwrap_or_else(|| blocks_to_default_workbook(&asset, &blocks));

    let bytes = match build_custom_workbook_xlsx_bytes(&workbook) {
        Ok(b) => b,
        Err(e) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, &e),
    };
    let safe_name = format!("moa_workbook_{}.xlsx", asset.public_id.as_simple());
    (
        StatusCode::OK,
        [
            (
                CONTENT_TYPE,
                "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
            ),
            (CACHE_CONTROL, "no-store"),
            (
                CONTENT_DISPOSITION,
                &format!("attachment; filename=\"{safe_name}\""),
            ),
        ],
        bytes,
    )
        .into_response()
}

#[derive(Deserialize)]
pub struct ExportCsvQuery {
    pub include_reference: Option<String>,
    pub block_index: Option<i32>,
}

pub async fn get_atlas_asset_export_csv(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Path(id_str): Path<String>,
    Query(q): Query<ExportCsvQuery>,
) -> Response {
    let sess = match require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "GET /atlas/api/assets/{id}/export-csv",
        false,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    if !can_access_atlas(&sess.user) {
        return json_err(StatusCode::FORBIDDEN, "권한이 없습니다");
    }
    let Ok(public_id) = Uuid::parse_str(id_str.trim()) else {
        return json_err(StatusCode::BAD_REQUEST, "올바르지 않은 자산 ID입니다");
    };
    let viewer = build_viewer(&sess, q.include_reference.as_deref());
    let Ok(Some((asset, _cols, blocks, _lin))) =
        state.db.get_atlas_asset_detail(viewer, public_id).await
    else {
        return json_err(StatusCode::NOT_FOUND, "자산을 찾을 수 없습니다");
    };
    let target_idx = q.block_index.unwrap_or(0);
    let Some(block) = blocks.iter().find(|b| b.block_index == target_idx) else {
        return json_err(StatusCode::NOT_FOUND, "대상 시트/블록을 찾을 수 없습니다");
    };

    let mut csv = String::from("\u{feff}");
    if let Some(hdrs) = block.headers_json.as_array() {
        let line: Vec<String> = hdrs
            .iter()
            .map(|h| csv_escape_cell(h.as_str().unwrap_or("")))
            .collect();
        csv.push_str(&line.join(","));
        csv.push('\n');
    }
    if let Some(rows) = block.rows_json.as_array() {
        for r in rows {
            if let Some(cells) = r.as_array() {
                let line: Vec<String> = cells
                    .iter()
                    .map(|c| {
                        let txt = match c {
                            Value::String(s) => s.clone(),
                            Value::Number(n) => n.to_string(),
                            Value::Bool(b) => b.to_string(),
                            _ => String::new(),
                        };
                        csv_escape_cell(&txt)
                    })
                    .collect();
                csv.push_str(&line.join(","));
                csv.push('\n');
            }
        }
    }

    let safe_name = format!(
        "atlas_{}_b{}.csv",
        asset.public_id.as_simple(),
        block.block_index
    );
    (
        StatusCode::OK,
        [
            (CONTENT_TYPE, "text/csv; charset=utf-8"),
            (CACHE_CONTROL, "no-store"),
            (
                CONTENT_DISPOSITION,
                &format!("attachment; filename=\"{safe_name}\""),
            ),
        ],
        csv,
    )
        .into_response()
}

pub async fn get_atlas_lineage(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Query(q): Query<RefQuery>,
) -> Response {
    let sess = match require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "GET /atlas/api/lineage",
        false,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    if !can_access_atlas(&sess.user) {
        return json_err(StatusCode::FORBIDDEN, "권한이 없습니다");
    }
    let viewer = build_viewer(&sess, q.include_reference.as_deref());
    match state
        .db
        .list_atlas_lineage_graph(viewer, q.dept.as_deref())
        .await
    {
        Ok(edges) => no_store_json(StatusCode::OK, json!({ "edges": edges })),
        Err(_) => json_err(StatusCode::INTERNAL_SERVER_ERROR, "계보 조회 실패"),
    }
}

#[derive(Deserialize)]
pub struct LineageCreateBody {
    pub upstream_public_id: String,
    pub downstream_public_id: String,
    pub relation_kind: Option<String>,
    pub evidence_note: Option<String>,
}

pub async fn post_atlas_lineage(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Json(body): Json<LineageCreateBody>,
) -> Response {
    let sess = match require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "POST /atlas/api/lineage",
        true,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    if !matches!(sess.user.role.as_str(), ROLE_ADMIN | ROLE_MANAGER) {
        return json_err(StatusCode::FORBIDDEN, "관리자 또는 팀장만 계보를 연결할 수 있습니다");
    }
    let (Ok(up_uid), Ok(dn_uid)) = (
        Uuid::parse_str(body.upstream_public_id.trim()),
        Uuid::parse_str(body.downstream_public_id.trim()),
    ) else {
        return json_err(StatusCode::BAD_REQUEST, "올바르지 않은 자산 UUID입니다");
    };
    if up_uid == dn_uid {
        return json_err(StatusCode::BAD_REQUEST, "자기 자신을 연결할 수 없습니다");
    }
    let rel = body
        .relation_kind
        .as_deref()
        .unwrap_or("source_to_looker_studio")
        .trim();
    if !matches!(
        rel,
        "bq_view_source"
            | "sheets_to_bq"
            | "source_to_looker_studio"
            | "source_to_slide"
            | "doc_embeds_link"
            | "manual_link"
    ) {
        return json_err(StatusCode::BAD_REQUEST, "지원하지 않는 계보 관계 유형입니다");
    }
    let viewer = build_viewer(&sess, None);
    let (Ok(Some((up_a, _, _, _))), Ok(Some((dn_a, _, _, _)))) = (
        state.db.get_atlas_asset_detail(viewer, up_uid).await,
        state.db.get_atlas_asset_detail(viewer, dn_uid).await,
    ) else {
        return json_err(StatusCode::NOT_FOUND, "상류 또는 하류 자산을 찾을 수 없습니다");
    };
    let note: String = body
        .evidence_note
        .as_deref()
        .unwrap_or("수동 계보 연결")
        .trim()
        .chars()
        .take(300)
        .collect();
    if state
        .db
        .upsert_atlas_lineage_edge(up_a.id, dn_a.id, rel, &note, sess.user.id)
        .await
        .is_err()
    {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "계보 저장 실패");
    }
    no_store_json(StatusCode::CREATED, json!({ "ok": true }))
}

pub async fn get_atlas_connections(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let sess = match require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "GET /atlas/api/connections",
        false,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    if !can_access_atlas(&sess.user) {
        return json_err(StatusCode::FORBIDDEN, "권한이 없습니다");
    }
    match state
        .db
        .list_atlas_connections(sess.user.id, can_admin(&sess.user.role))
        .await
    {
        Ok(connections) => no_store_json(StatusCode::OK, json!({ "connections": connections })),
        Err(_) => json_err(StatusCode::INTERNAL_SERVER_ERROR, "연결 목록 조회 실패"),
    }
}

#[derive(Deserialize)]
pub struct ConnectionCreateBody {
    pub provider: String,
    pub label: String,
    pub default_dept_code: Option<String>,
    pub account_hint: Option<String>,
    pub config_json: Option<Value>,
    pub secret: Option<String>,
}

pub async fn post_atlas_connection(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Json(body): Json<ConnectionCreateBody>,
) -> Response {
    let sess = match require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "POST /atlas/api/connections",
        true,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    if !can_access_atlas(&sess.user) || sess.acting {
        return json_err(StatusCode::FORBIDDEN, "커넥터 등록 권한이 없습니다");
    }
    let raw_provider = body.provider.trim();
    if !is_valid_provider(raw_provider) {
        return json_err(StatusCode::BAD_REQUEST, "지원하지 않는 커넥터 유형입니다");
    }
    let sec_trimmed = body.secret.as_deref().map(str::trim).unwrap_or("");
    let embedded_gemini = extract_embedded_gemini_key(sec_trimmed);
    let (provider, effective_secret) = if let Some(clean_key) = embedded_gemini {
        ("gemini", clean_key)
    } else {
        (raw_provider, sec_trimmed.to_string())
    };
    if matches!(provider, "google_sa" | "bigquery")
        && !effective_secret.is_empty()
        && !effective_secret.starts_with('{')
    {
        return json_err(
            StatusCode::BAD_REQUEST,
            "Google Service Account는 JSON 형식({...})이어야 합니다. Gemini API 키(AIza...)는 커넥터 유형에서 'Google Gemini API 키'를 선택하세요.",
        );
    }
    if provider != "looker_studio" && !can_admin(&sess.user.role) {
        return json_err(
            StatusCode::FORBIDDEN,
            "외부 API 인증 커넥터는 관리자만 등록할 수 있습니다",
        );
    }
    let label = body.label.trim();
    if label.is_empty() || label.chars().count() > 120 {
        return json_err(StatusCode::BAD_REQUEST, "연결 이름은 1~120자여야 합니다");
    }
    let dept = body
        .default_dept_code
        .as_deref()
        .unwrap_or("strategy")
        .trim();
    if !is_valid_dept_code(dept) {
        return json_err(StatusCode::BAD_REQUEST, "올바르지 않은 부서 코드입니다");
    }
    let hint: String = body
        .account_hint
        .as_deref()
        .unwrap_or("")
        .trim()
        .chars()
        .take(120)
        .collect();
    let cfg = body.config_json.unwrap_or_else(|| json!({}));
    if !cfg.is_object() || cfg.to_string().len() > 65_536 {
        return json_err(StatusCode::BAD_REQUEST, "설정 JSON 크기가 올바르지 않습니다");
    }

    let (enc_ct, enc_nonce) = if !effective_secret.is_empty() {
        let aad = format!("provider:{provider}");
        match encrypt_connector_secret(&state.config.app_secret, &aad, effective_secret.as_bytes()) {
            Ok((ct, nn)) => (Some(ct), Some(nn)),
            Err(msg) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, &msg),
        }
    } else {
        (None, None)
    };

    let created = match state
        .db
        .create_atlas_connection(
            sess.user.id,
            provider,
            label,
            dept,
            &hint,
            &cfg,
            enc_ct.as_deref(),
            enc_nonce.as_deref(),
        )
        .await
    {
        Ok(c) => c,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "커넥터 저장 실패"),
    };

    // For Looker Studio URL registration, immediately register the catalog asset + upstream links
    if provider == "looker_studio" {
        if let Some(url) = cfg.get("looker_report_url").and_then(|v| v.as_str()) {
            let urls = extract_looker_studio_urls(url);
            if let Some(canon_url) = urls.first() {
                let sens = json!({});
                let empty_arr = json!([]);
                let sha = sha256_str(canon_url);
                let a_in = UpsertAtlasAssetInput {
                    connection_id: Some(created.id),
                    source_system: "looker_studio",
                    external_id: canon_url,
                    external_url: canon_url,
                    folder_trail: "Looker Studio (무료)",
                    title: label,
                    summary: "무료 Looker Studio 대시보드 (계보·스냅샷 관리)",
                    dept_code: dept,
                    doc_genre: "dashboard",
                    work_status: "recurring",
                    is_reference_archive: false,
                    owner_user_id: sess.user.id,
                    team_id: None,
                    visibility: "company",
                    sensitivity_flags: &sens,
                    period_min: "",
                    period_max: "",
                    covered_months: &[],
                    topic_tags: &[],
                    sheet_or_tab_names: &[],
                    row_count: 0,
                    block_count: 1,
                    byte_size: 0,
                    file_ext: "url",
                    content_sha256: &sha,
                };
                let b_in = UpsertAtlasBlockInput {
                    block_index: 0,
                    block_kind: "looker_snapshot",
                    block_title: label,
                    location_label: canon_url,
                    headers_json: &empty_arr,
                    rows_json: &empty_arr,
                    plain_text: canon_url,
                    period_months: &[],
                    topic_tags: &[],
                    row_count: 0,
                    block_sha256: &sha,
                };
                if let Ok(dn_id) = state
                    .db
                    .upsert_atlas_asset_with_children(&a_in, &[], &[b_in])
                    .await
                {
                    if let Some(ups) = cfg
                        .get("upstream_asset_public_ids")
                        .and_then(|v| v.as_array())
                    {
                        let viewer = build_viewer(&sess, None);
                        for u in ups {
                            if let Some(Ok(uid)) = u.as_str().map(Uuid::parse_str) {
                                if let Ok(Some((up_a, _, _, _))) =
                                    state.db.get_atlas_asset_detail(viewer, uid).await
                                {
                                    let _ = state
                                        .db
                                        .upsert_atlas_lineage_edge(
                                            up_a.id,
                                            dn_id,
                                            "source_to_looker_studio",
                                            "Looker Studio 연결 데이터 원천",
                                            sess.user.id,
                                        )
                                        .await;
                                }
                            }
                        }
                    }
                    let _ = state
                        .db
                        .update_atlas_connection_status(created.id, "active", Some(1), "", false)
                        .await;
                }
            }
        }
    }

    write_atlas_audit(
        &state,
        &ctx,
        &sess.user,
        "atlas.connection.create",
        Some("atlas_connection"),
        Some(created.id),
        Some(&created.label),
        "allow",
        Some(&json!({ "provider": provider, "dept": dept })),
        &format!("데이터 지도 커넥터 등록: {} ({})", created.label, provider),
    )
    .await;

    no_store_json(StatusCode::CREATED, json!({ "connection": created }))
}

#[derive(Deserialize)]
pub struct ConnectionUpdateBody {
    pub label: Option<String>,
    pub default_dept_code: Option<String>,
    pub account_hint: Option<String>,
    pub config_json: Option<Value>,
    pub secret: Option<String>,
}

pub async fn patch_atlas_connection(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Path(id_str): Path<String>,
    Json(body): Json<ConnectionUpdateBody>,
) -> Response {
    let sess = match require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "PATCH /atlas/api/connections/{id}",
        true,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    if !can_access_atlas(&sess.user) || sess.acting {
        return json_err(StatusCode::FORBIDDEN, "커넥터 수정 권한이 없습니다");
    }
    let Ok(pub_id) = Uuid::parse_str(id_str.trim()) else {
        return json_err(StatusCode::BAD_REQUEST, "올바르지 않은 연결 ID입니다");
    };
    let Some(conn) = state
        .db
        .find_atlas_connection_secret_by_public_id(pub_id)
        .await
        .ok()
        .flatten()
    else {
        return json_err(StatusCode::NOT_FOUND, "연결을 찾을 수 없습니다");
    };
    if conn.owner_user_id != sess.user.id && !can_admin(&sess.user.role) {
        return json_err(StatusCode::FORBIDDEN, "수정 권한이 없습니다");
    }
    if conn.provider != "looker_studio" && !can_admin(&sess.user.role) {
        return json_err(StatusCode::FORBIDDEN, "관리자만 API 커넥터를 수정할 수 있습니다");
    }

    let label = body
        .label
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&conn.label);
    if label.chars().count() > 120 {
        return json_err(StatusCode::BAD_REQUEST, "연결 이름은 120자 이하여야 합니다");
    }
    let dept = body
        .default_dept_code
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&conn.default_dept_code);
    if !is_valid_dept_code(dept) {
        return json_err(StatusCode::BAD_REQUEST, "올바르지 않은 부서 코드입니다");
    }
    let hint: String = body
        .account_hint
        .as_deref()
        .map(str::trim)
        .unwrap_or(&conn.account_hint)
        .chars()
        .take(120)
        .collect();
    let cfg = body.config_json.unwrap_or_else(|| conn.config_json.clone());
    if !cfg.is_object() || cfg.to_string().len() > 65_536 {
        return json_err(StatusCode::BAD_REQUEST, "설정 JSON이 올바르지 않습니다");
    }

    let raw_sec = body.secret.as_deref().map(str::trim).unwrap_or("");
    let (enc_ct, enc_nn) = if !raw_sec.is_empty() {
        let effective = if conn.provider == "gemini" {
            extract_embedded_gemini_key(raw_sec).unwrap_or_else(|| raw_sec.to_string())
        } else {
            raw_sec.to_string()
        };
        let aad = format!("provider:{}", conn.provider);
        match encrypt_connector_secret(&state.config.app_secret, &aad, effective.as_bytes()) {
            Ok((ct, nn)) => (Some(ct), Some(nn)),
            Err(e) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, &e),
        }
    } else {
        (None, None)
    };

    match state
        .db
        .update_atlas_connection(
            conn.id,
            label,
            dept,
            &hint,
            &cfg,
            enc_ct.as_deref(),
            enc_nn.as_deref(),
        )
        .await
    {
        Ok(Some(updated)) => {
            write_atlas_audit(
                &state,
                &ctx,
                &sess.user,
                "atlas.connection.update",
                Some("atlas_connection"),
                Some(conn.id),
                Some(&updated.label),
                "allow",
                Some(&json!({ "provider": updated.provider, "dept": dept, "secret_rotated": !raw_sec.is_empty() })),
                &format!("데이터 지도 커넥터 수정: {}", updated.label),
            )
            .await;
            no_store_json(StatusCode::OK, json!({ "ok": true, "connection": updated }))
        }
        Ok(None) => json_err(StatusCode::NOT_FOUND, "연결을 찾을 수 없습니다"),
        Err(_) => json_err(StatusCode::INTERNAL_SERVER_ERROR, "커넥터 수정 실패"),
    }
}

pub async fn delete_atlas_connection(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Path(id_str): Path<String>,
) -> Response {
    let sess = match require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "DELETE /atlas/api/connections/{id}",
        true,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    let Ok(pub_id) = Uuid::parse_str(id_str.trim()) else {
        return json_err(StatusCode::BAD_REQUEST, "올바르지 않은 연결 ID입니다");
    };
    let Some(conn) = state
        .db
        .find_atlas_connection_secret_by_public_id(pub_id)
        .await
        .ok()
        .flatten()
    else {
        return json_err(StatusCode::NOT_FOUND, "연결을 찾을 수 없습니다");
    };
    if conn.owner_user_id != sess.user.id && !can_admin(&sess.user.role) {
        return json_err(StatusCode::FORBIDDEN, "삭제 권한이 없습니다");
    }
    if state.db.delete_atlas_connection(conn.id).await.unwrap_or(false) {
        write_atlas_audit(
            &state,
            &ctx,
            &sess.user,
            "atlas.connection.delete",
            Some("atlas_connection"),
            Some(conn.id),
            Some(&conn.label),
            "allow",
            None,
            &format!("데이터 지도 커넥터 삭제: {}", conn.label),
        )
        .await;
        no_store_json(StatusCode::OK, json!({ "ok": true }))
    } else {
        json_err(StatusCode::INTERNAL_SERVER_ERROR, "삭제 실패")
    }
}

async fn resolve_connection_access_token(
    state: &AppState,
    conn: &moa_db::atlas::AtlasConnectionSecretRow,
) -> Result<(String, String), String> {
    let Some(ct) = conn.encrypted_secret.as_deref() else {
        return Err("저장된 인증 비밀이 없습니다".to_string());
    };
    let Some(nonce) = conn.secret_nonce.as_deref() else {
        return Err("인증 nonce가 없습니다".to_string());
    };
    let aad = format!("provider:{}", conn.provider);
    let plain_bytes = decrypt_connector_secret(&state.config.app_secret, &aad, ct, nonce)?;
    let secret_str = String::from_utf8(plain_bytes)
        .map_err(|_| "복호화된 비밀 인코딩 오류".to_string())?;

    match conn.provider.as_str() {
        "notion" => Ok((secret_str, String::new())),
        "google_sa" | "bigquery" if secret_str.trim_start().starts_with('{') => {
            exchange_service_account_token(&secret_str, GOOGLE_READONLY_SCOPES).await
        }
        "google_oauth" | "bigquery" => {
            let tok_json: Value = serde_json::from_str(&secret_str).unwrap_or_else(|_| json!({}));
            let refresh_tok = tok_json
                .get("refresh_token")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            if !refresh_tok.is_empty() {
                let cid = std::env::var("MOA_GCP_OAUTH_CLIENT_ID").unwrap_or_default();
                let csec = std::env::var("MOA_ATLAS_GCP_CLIENT_SECRET").ok();
                if !cid.is_empty() {
                    if let Ok(fresh) =
                        refresh_google_oauth_token(&cid, csec.as_deref(), refresh_tok).await
                    {
                        return Ok((fresh, String::new()));
                    }
                }
            }
            let access = tok_json
                .get("access_token")
                .and_then(|v| v.as_str())
                .unwrap_or(&secret_str)
                .to_string();
            Ok((access, String::new()))
        }
        _ => Ok((secret_str, String::new())),
    }
}

pub async fn post_atlas_connection_test(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Path(id_str): Path<String>,
) -> Response {
    let sess = match require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "POST /atlas/api/connections/{id}/test",
        true,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    if !can_admin(&sess.user.role) || sess.acting {
        return json_err(StatusCode::FORBIDDEN, "관리자만 커넥터를 테스트할 수 있습니다");
    }
    let Ok(pub_id) = Uuid::parse_str(id_str.trim()) else {
        return json_err(StatusCode::BAD_REQUEST, "올바르지 않은 연결 ID입니다");
    };
    let Some(conn) = state
        .db
        .find_atlas_connection_secret_by_public_id(pub_id)
        .await
        .ok()
        .flatten()
    else {
        return json_err(StatusCode::NOT_FOUND, "연결을 찾을 수 없습니다");
    };

    let res = match conn.provider.as_str() {
        "notion" => match resolve_connection_access_token(&state, &conn).await {
            Ok((tok, _)) => test_notion_connection(&tok).await,
            Err(e) => Err(e),
        },
        "google_oauth" | "google_sa" | "bigquery" => {
            match resolve_connection_access_token(&state, &conn).await {
                Ok((tok, proj)) => match list_drive_files(&tok, None, 3).await {
                    Ok(files) => Ok(format!(
                        "연결 확인 (Drive 샘플 {}건, BQ 프로젝트: {})",
                        files.len(),
                        if proj.is_empty() { "-" } else { &proj }
                    )),
                    Err(e) => Err(e),
                },
                Err(e) => Err(e),
            }
        }
        "looker_studio" => Ok("Looker Studio URL 카탈로그 활성".to_string()),
        "gemini" => match resolve_connection_access_token(&state, &conn).await {
            Ok((tok, _)) => gemini_test_api_key(&tok).await,
            Err(e) => Err(e),
        },
        _ => Err("지원하지 않는 프로바이더".to_string()),
    };

    match res {
        Ok(msg) => {
            let _ = state
                .db
                .update_atlas_connection_status(conn.id, "active", None, "", true)
                .await;
            no_store_json(StatusCode::OK, json!({ "ok": true, "message": msg }))
        }
        Err(err) => {
            let _ = state
                .db
                .update_atlas_connection_status(conn.id, "error", None, &err, true)
                .await;
            json_err(StatusCode::BAD_GATEWAY, &err)
        }
    }
}

async fn persist_collected_assets(
    state: &AppState,
    conn_id: i64,
    dept_code: &str,
    owner_user_id: i64,
    collected: Vec<CollectedAsset>,
) -> Result<usize, String> {
    let mut count = 0usize;
    let mut ext_to_db_id: Vec<(String, String, i64)> = Vec::new();

    for asset in &collected {
        let col_inputs: Vec<UpsertAtlasColumnInput<'_>> = asset
            .columns
            .iter()
            .map(|c| UpsertAtlasColumnInput {
                sheet_or_section: &c.sheet_or_section,
                col_ordinal: c.col_ordinal,
                col_name: &c.col_name,
                normalized_metric: &c.normalized_metric,
                data_type: &c.data_type,
                unit_hint: &c.unit_hint,
                sample_values: &c.sample_values,
            })
            .collect();
        let blk_inputs: Vec<UpsertAtlasBlockInput<'_>> = asset
            .blocks
            .iter()
            .map(|b| UpsertAtlasBlockInput {
                block_index: b.block_index,
                block_kind: &b.block_kind,
                block_title: &b.block_title,
                location_label: &b.location_label,
                headers_json: &b.headers_json,
                rows_json: &b.rows_json,
                plain_text: &b.plain_text,
                period_months: &b.period_months,
                topic_tags: &b.topic_tags,
                row_count: b.row_count,
                block_sha256: "",
            })
            .collect();
        let total_rows: i32 = asset.blocks.iter().map(|b| b.row_count).sum();
        let sha = sha256_str(&format!("{}:{}:{}", asset.source_system, asset.external_id, asset.title));

        let a_in = UpsertAtlasAssetInput {
            connection_id: Some(conn_id),
            source_system: &asset.source_system,
            external_id: &asset.external_id,
            external_url: &asset.external_url,
            folder_trail: &asset.folder_trail,
            title: &asset.title,
            summary: &asset.summary,
            dept_code,
            doc_genre: &asset.doc_genre,
            work_status: &asset.work_status,
            is_reference_archive: false,
            owner_user_id,
            team_id: None,
            visibility: "company",
            sensitivity_flags: &asset.sensitivity_flags,
            period_min: &asset.period_min,
            period_max: &asset.period_max,
            covered_months: &asset.covered_months,
            topic_tags: &asset.topic_tags,
            sheet_or_tab_names: &asset.sheet_or_tab_names,
            row_count: total_rows,
            block_count: blk_inputs.len() as i32,
            byte_size: 0,
            file_ext: "",
            content_sha256: &sha,
        };

        let asset_id = state
            .db
            .upsert_atlas_asset_with_children(&a_in, &col_inputs, &blk_inputs)
            .await
            .map_err(|e| format!("DB 적재 실패({}): {e}", asset.title))?;
        count += 1;
        ext_to_db_id.push((asset.source_system.clone(), asset.external_id.clone(), asset_id));

        // Auto-register embedded Looker Studio URLs & lineage
        for lurl in &asset.discovered_looker_urls {
            let empty = json!({});
            let empty_arr = json!([]);
            let ltitle = format!("Looker Studio ({})", lurl.rsplit('/').next().unwrap_or("report"));
            let lsha = sha256_str(lurl);
            let l_in = UpsertAtlasAssetInput {
                connection_id: Some(conn_id),
                source_system: "looker_studio",
                external_id: lurl,
                external_url: lurl,
                folder_trail: "Looker Studio (자동 발굴)",
                title: &ltitle,
                summary: "문서 내 링크에서 자동 발굴된 무료 Looker Studio 리포트",
                dept_code,
                doc_genre: "dashboard",
                work_status: "recurring",
                is_reference_archive: false,
                owner_user_id,
                team_id: None,
                visibility: "company",
                sensitivity_flags: &empty,
                period_min: "",
                period_max: "",
                covered_months: &[],
                topic_tags: &[],
                sheet_or_tab_names: &[],
                row_count: 0,
                block_count: 1,
                byte_size: 0,
                file_ext: "url",
                content_sha256: &lsha,
            };
            let b = UpsertAtlasBlockInput {
                block_index: 0,
                block_kind: "looker_snapshot",
                block_title: &ltitle,
                location_label: lurl,
                headers_json: &empty_arr,
                rows_json: &empty_arr,
                plain_text: lurl,
                period_months: &[],
                topic_tags: &[],
                row_count: 0,
                block_sha256: &lsha,
            };
            if let Ok(dn_id) = state.db.upsert_atlas_asset_with_children(&l_in, &[], &[b]).await {
                let _ = state
                    .db
                    .upsert_atlas_lineage_edge(asset_id, dn_id, "doc_embeds_link", "본문 내 Looker Studio 링크", owner_user_id)
                    .await;
            }
        }
    }

    // Link BigQuery VIEW upstream tables and Google doc/slide -> Sheets references
    for (idx, asset) in collected.iter().enumerate() {
        let dn_id = ext_to_db_id[idx].2;
        for src_bq in &asset.discovered_bq_sources {
            if let Ok(Some(up_id)) = state
                .db
                .find_atlas_asset_id_by_external("bigquery_table", src_bq)
                .await
            {
                let _ = state
                    .db
                    .upsert_atlas_lineage_edge(up_id, dn_id, "bq_view_source", "BigQuery VIEW SQL 참조", owner_user_id)
                    .await;
            }
        }
        for (ref_sys, ref_id) in &asset.discovered_google_refs {
            if let Ok(Some(up_id)) = state
                .db
                .find_atlas_asset_id_by_external(ref_sys, ref_id)
                .await
            {
                let _ = state
                    .db
                    .upsert_atlas_lineage_edge(up_id, dn_id, "source_to_slide", "문서/슬라이드 참조 링크", owner_user_id)
                    .await;
            }
        }
    }

    Ok(count)
}

pub async fn post_atlas_connection_sync(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Path(id_str): Path<String>,
) -> Response {
    let sess = match require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "POST /atlas/api/connections/{id}/sync",
        true,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    if !can_admin(&sess.user.role) || sess.acting {
        return json_err(StatusCode::FORBIDDEN, "관리자만 커넥터 동기화를 실행할 수 있습니다");
    }
    let Ok(pub_id) = Uuid::parse_str(id_str.trim()) else {
        return json_err(StatusCode::BAD_REQUEST, "올바르지 않은 연결 ID입니다");
    };
    let Some(conn) = state
        .db
        .find_atlas_connection_secret_by_public_id(pub_id)
        .await
        .ok()
        .flatten()
    else {
        return json_err(StatusCode::NOT_FOUND, "연결을 찾을 수 없습니다");
    };

    let sync_res: Result<Vec<CollectedAsset>, String> = match conn.provider.as_str() {
        "notion" => match resolve_connection_access_token(&state, &conn).await {
            Ok((tok, _)) => sync_notion_workspace(&tok, 80).await,
            Err(e) => Err(e),
        },
        "google_oauth" | "google_sa" => match resolve_connection_access_token(&state, &conn).await {
            Ok((tok, _)) => {
                let mut out = Vec::new();
                let mut seen_ids = HashSet::new();
                let folder_opt = conn
                    .config_json
                    .get("root_folder_id")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty());
                if let Ok(files) = list_drive_files(&tok, folder_opt, 60).await {
                    for f in files {
                        let fid = f.get("id").and_then(|v| v.as_str()).unwrap_or("");
                        let mime = f.get("mimeType").and_then(|v| v.as_str()).unwrap_or("");
                        if fid.is_empty() || !seen_ids.insert(fid.to_string()) {
                            continue;
                        }
                        match mime {
                            "application/vnd.google-apps.spreadsheet" => {
                                if let Ok(a) = fetch_google_spreadsheet(&tok, fid).await {
                                    out.push(a);
                                }
                            }
                            "application/vnd.google-apps.presentation" => {
                                if let Ok(a) = fetch_google_presentation(&tok, fid).await {
                                    out.push(a);
                                }
                            }
                            "application/vnd.google-apps.document" => {
                                if let Ok(a) = fetch_google_document(&tok, fid).await {
                                    out.push(a);
                                }
                            }
                            _ => {}
                        }
                    }
                }
                for (key, kind) in [
                    ("spreadsheet_ids", "sheet"),
                    ("presentation_ids", "slide"),
                    ("doc_ids", "doc"),
                ] {
                    if let Some(arr) = conn.config_json.get(key).and_then(|v| v.as_array()) {
                        for id_val in arr {
                            let Some(fid) = id_val.as_str().map(str::trim) else {
                                continue;
                            };
                            if fid.is_empty() || !seen_ids.insert(fid.to_string()) {
                                continue;
                            }
                            let fetched = match kind {
                                "sheet" => fetch_google_spreadsheet(&tok, fid).await,
                                "slide" => fetch_google_presentation(&tok, fid).await,
                                _ => fetch_google_document(&tok, fid).await,
                            };
                            if let Ok(a) = fetched {
                                out.push(a);
                            }
                        }
                    }
                }
                Ok(out)
            }
            Err(e) => Err(e),
        },
        "bigquery" => match resolve_connection_access_token(&state, &conn).await {
            Ok((tok, sa_proj)) => {
                let project_id = conn
                    .config_json
                    .get("project_id")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or(&sa_proj);
                if project_id.is_empty() {
                    Err("BigQuery project_id가 설정되지 않았습니다".to_string())
                } else {
                    let datasets: Vec<String> = conn
                        .config_json
                        .get("dataset_ids")
                        .and_then(|v| v.as_array())
                        .map(|a| {
                            a.iter()
                                .filter_map(|x| x.as_str().map(|s| s.trim().to_string()))
                                .filter(|s| !s.is_empty())
                                .collect()
                        })
                        .unwrap_or_default();
                    let queries: Vec<(String, String)> = conn
                        .config_json
                        .get("saved_queries")
                        .and_then(|v| v.as_array())
                        .map(|a| {
                            a.iter()
                                .filter_map(|x| {
                                    Some((
                                        x.get("title")?.as_str()?.to_string(),
                                        x.get("sql")?.as_str()?.to_string(),
                                    ))
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    let max_bytes = conn
                        .config_json
                        .get("max_scan_bytes")
                        .and_then(|v| v.as_i64())
                        .unwrap_or(DEFAULT_MAX_BQ_SCAN_BYTES)
                        .clamp(1024 * 1024, 10 * 1024 * 1024 * 1024);
                    fetch_bigquery_processed_assets(&tok, project_id, &datasets, &queries, max_bytes)
                        .await
                }
            }
            Err(e) => Err(e),
        },
        _ => Ok(Vec::new()),
    };

    match sync_res {
        Ok(items) => {
            match persist_collected_assets(
                &state,
                conn.id,
                &conn.default_dept_code,
                sess.user.id,
                items,
            )
            .await
            {
                Ok(n) => {
                    let _ = state
                        .db
                        .update_atlas_connection_status(
                            conn.id,
                            "active",
                            Some(n as i32),
                            "",
                            false,
                        )
                        .await;
                    write_atlas_audit(
                        &state,
                        &ctx,
                        &sess.user,
                        "atlas.connection.sync",
                        Some("atlas_connection"),
                        Some(conn.id),
                        Some(&conn.label),
                        "allow",
                        Some(&json!({ "synced": n })),
                        &format!("데이터 지도 커넥터 동기화: {} ({n}건)", conn.label),
                    )
                    .await;
                    let (wb_refreshed, wb_ai_mode) =
                        refresh_company_workboard_internal(&state, &sess, false, None)
                            .await
                            .map(|(snap, skipped)| (!skipped, snap.ai_mode))
                            .unwrap_or((false, "deterministic".to_string()));
                    no_store_json(
                        StatusCode::OK,
                        json!({
                            "ok": true,
                            "synced": n,
                            "workboard_refreshed": wb_refreshed,
                            "workboard_ai_mode": wb_ai_mode,
                        }),
                    )
                }
                Err(e) => {
                    let _ = state
                        .db
                        .update_atlas_connection_status(conn.id, "error", None, &e, false)
                        .await;
                    json_err(StatusCode::INTERNAL_SERVER_ERROR, &e)
                }
            }
        }
        Err(e) => {
            let _ = state
                .db
                .update_atlas_connection_status(conn.id, "error", None, &e, false)
                .await;
            json_err(StatusCode::BAD_GATEWAY, &e)
        }
    }
}

#[derive(Deserialize)]
pub struct GoogleOAuthStartBody {
    pub label: Option<String>,
    pub default_dept_code: Option<String>,
    pub root_folder_id: Option<String>,
}

pub async fn post_atlas_oauth_google_start(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Json(body): Json<GoogleOAuthStartBody>,
) -> Response {
    let sess = match require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "POST /atlas/api/oauth/google/start",
        true,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    if !can_admin(&sess.user.role) || sess.acting {
        return json_err(StatusCode::FORBIDDEN, "관리자만 Google OAuth를 연결할 수 있습니다");
    }
    let client_id = std::env::var("MOA_GCP_OAUTH_CLIENT_ID")
        .ok()
        .map(|s| s.trim().to_string())
        .unwrap_or_default();
    if client_id.is_empty() {
        return json_err(
            StatusCode::BAD_REQUEST,
            "서버 .env에 MOA_GCP_OAUTH_CLIENT_ID가 설정되지 않았습니다. Service Account JSON 방식을 사용하거나 Client ID를 설정하세요.",
        );
    }

    let raw_state = random_hex_token(24);
    let state_hash = sha256_hex(raw_state.as_bytes());
    let (verifier, challenge) = generate_pkce_pair();
    let aad = format!("oauth_state:{}", sess.user.id);
    let Ok((enc_v, v_nonce)) =
        encrypt_connector_secret(&state.config.app_secret, &aad, verifier.as_bytes())
    else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "PKCE 상태 암호화 실패");
    };

    let dept = body
        .default_dept_code
        .as_deref()
        .unwrap_or("strategy")
        .trim();
    if !is_valid_dept_code(dept) {
        return json_err(StatusCode::BAD_REQUEST, "올바르지 않은 부서 코드입니다");
    }
    let label = body
        .label
        .as_deref()
        .unwrap_or("Google Workspace (OAuth)")
        .trim();
    let cfg = json!({
        "root_folder_id": body.root_folder_id.as_deref().unwrap_or("").trim(),
    });
    if state
        .db
        .create_atlas_oauth_state(
            &state_hash,
            sess.user.id,
            "google_oauth",
            label,
            dept,
            &cfg,
            &enc_v,
            &v_nonce,
        )
        .await
        .is_err()
    {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "OAuth 상태 저장 실패");
    }

    let redirect_uri = format!("{}/atlas/oauth/google/callback", state.config.app_url);
    let auth_url = build_google_oauth_authorize_url(&client_id, &redirect_uri, &raw_state, &challenge);
    no_store_json(StatusCode::OK, json!({ "authorize_url": auth_url }))
}

#[derive(Deserialize)]
pub struct GoogleOAuthCallbackQuery {
    pub state: Option<String>,
    pub code: Option<String>,
    pub error: Option<String>,
}

pub async fn get_atlas_oauth_google_callback(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Query(q): Query<GoogleOAuthCallbackQuery>,
) -> Response {
    let Some(sess) = resolve_session_with_ip(&state, &headers, ctx.client_ip.as_deref()).await
    else {
        return redirect_found("/tbox/login?to=/atlas/");
    };
    if !can_admin(&sess.user.role) || sess.acting {
        return no_store_html(StatusCode::FORBIDDEN, "권한이 없습니다".to_string());
    }
    if let Some(err) = q.error.as_deref() {
        return no_store_html(
            StatusCode::BAD_REQUEST,
            format!("Google OAuth 거부됨: {}", escape_html(err)),
        );
    }
    let (Some(raw_state), Some(code)) = (q.state.as_deref(), q.code.as_deref()) else {
        return no_store_html(StatusCode::BAD_REQUEST, "state 또는 code 누락".to_string());
    };
    let state_hash = sha256_hex(raw_state.as_bytes());
    let Ok(Some(st)) = state
        .db
        .consume_atlas_oauth_state(&state_hash, sess.user.id)
        .await
    else {
        return no_store_html(
            StatusCode::BAD_REQUEST,
            "만료되었거나 유효하지 않은 OAuth state입니다".to_string(),
        );
    };

    let aad = format!("oauth_state:{}", sess.user.id);
    let Ok(v_bytes) = decrypt_connector_secret(
        &state.config.app_secret,
        &aad,
        &st.encrypted_verifier,
        &st.verifier_nonce,
    ) else {
        return no_store_html(StatusCode::INTERNAL_SERVER_ERROR, "PKCE 복호화 실패".to_string());
    };
    let verifier = String::from_utf8_lossy(&v_bytes).to_string();
    let client_id = std::env::var("MOA_GCP_OAUTH_CLIENT_ID").unwrap_or_default();
    let client_secret = std::env::var("MOA_ATLAS_GCP_CLIENT_SECRET").ok();
    let redirect_uri = format!("{}/atlas/oauth/google/callback", state.config.app_url);

    let tok_json = match exchange_google_oauth_code(
        &client_id,
        client_secret.as_deref(),
        code,
        &verifier,
        &redirect_uri,
    )
    .await
    {
        Ok(v) => v,
        Err(e) => return no_store_html(StatusCode::BAD_GATEWAY, escape_html(&e)),
    };

    let Ok((ct, nonce)) = encrypt_connector_secret(
        &state.config.app_secret,
        "provider:google_oauth",
        tok_json.to_string().as_bytes(),
    ) else {
        return no_store_html(StatusCode::INTERNAL_SERVER_ERROR, "토큰 암호화 실패".to_string());
    };

    let _ = state
        .db
        .create_atlas_connection(
            sess.user.id,
            "google_oauth",
            &st.label,
            &st.default_dept_code,
            "",
            &st.config_json,
            Some(&ct),
            Some(&nonce),
        )
        .await;

    redirect_found("/atlas/#connectors")
}

pub struct ResolvedNotionOAuthApp {
    pub source: &'static str,
    pub client_id: String,
    pub client_secret: String,
    pub redirect_uri: String,
}

pub fn default_notion_oauth_redirect_uri(state: &AppState) -> String {
    format!(
        "{}/atlas/oauth/notion/callback",
        state.config.app_url.trim_end_matches('/')
    )
}

pub async fn load_notion_oauth_app_resolved(state: &AppState) -> Option<ResolvedNotionOAuthApp> {
    let default_redir = default_notion_oauth_redirect_uri(state);
    if let Ok(Some(row)) = state.db.get_atlas_oauth_app("notion").await {
        if !row.client_id.trim().is_empty() {
            if let Ok(sec_bytes) = decrypt_connector_secret(
                &state.config.app_secret,
                "oauth_app:notion",
                &row.encrypted_secret,
                &row.secret_nonce,
            ) {
                let sec = String::from_utf8_lossy(&sec_bytes).trim().to_string();
                if !sec.is_empty() {
                    let redir = if row.redirect_uri.trim().is_empty() {
                        default_redir
                    } else {
                        row.redirect_uri.trim().to_string()
                    };
                    return Some(ResolvedNotionOAuthApp {
                        source: "db",
                        client_id: row.client_id.trim().to_string(),
                        client_secret: sec,
                        redirect_uri: redir,
                    });
                }
            }
        }
    }
    let env_id = std::env::var("MOA_NOTION_OAUTH_CLIENT_ID")
        .ok()
        .map(|s| s.trim().to_string())
        .unwrap_or_default();
    let env_sec = std::env::var("MOA_NOTION_OAUTH_CLIENT_SECRET")
        .ok()
        .map(|s| s.trim().to_string())
        .unwrap_or_default();
    if !env_id.is_empty() && !env_sec.is_empty() {
        let env_redir = std::env::var("MOA_NOTION_OAUTH_REDIRECT_URI")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or(default_redir);
        return Some(ResolvedNotionOAuthApp {
            source: "env",
            client_id: env_id,
            client_secret: env_sec,
            redirect_uri: env_redir,
        });
    }
    None
}

pub async fn get_atlas_oauth_notion_app(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let sess = match require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "GET /atlas/api/oauth/notion/app",
        false,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    if !can_admin(&sess.user.role) || sess.acting {
        return json_err(StatusCode::FORBIDDEN, "관리자만 Notion OAuth 앱 설정을 조회할 수 있습니다");
    }
    let default_redir = default_notion_oauth_redirect_uri(&state);
    match load_notion_oauth_app_resolved(&state).await {
        Some(cfg) => no_store_json(
            StatusCode::OK,
            json!({
                "configured": true,
                "source": cfg.source,
                "client_id": cfg.client_id,
                "redirect_uri": cfg.redirect_uri,
                "default_redirect_uri": default_redir,
                "has_secret": true,
            }),
        ),
        None => no_store_json(
            StatusCode::OK,
            json!({
                "configured": false,
                "source": "none",
                "client_id": "",
                "redirect_uri": default_redir,
                "default_redirect_uri": default_redir,
                "has_secret": false,
            }),
        ),
    }
}

#[derive(Deserialize)]
pub struct NotionOAuthAppSaveBody {
    pub client_id: String,
    pub client_secret: Option<String>,
    pub redirect_uri: Option<String>,
    pub clear: Option<bool>,
}

pub async fn post_atlas_oauth_notion_app(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Json(body): Json<NotionOAuthAppSaveBody>,
) -> Response {
    let sess = match require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "POST /atlas/api/oauth/notion/app",
        true,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    if !can_admin(&sess.user.role) || sess.acting {
        return json_err(StatusCode::FORBIDDEN, "관리자만 Notion OAuth 앱 설정을 변경할 수 있습니다");
    }
    if body.clear.unwrap_or(false) {
        let _ = state.db.delete_atlas_oauth_app("notion").await;
        write_atlas_audit(
            &state,
            &ctx,
            &sess.user,
            "atlas.notion_oauth_app.clear",
            Some("atlas_oauth_app"),
            None,
            Some("notion"),
            "allow",
            None,
            "Notion OAuth 앱 설정 초기화",
        )
        .await;
        return no_store_json(StatusCode::OK, json!({ "ok": true, "configured": false }));
    }

    let cid = body.client_id.trim();
    if cid.is_empty() || cid.len() > 160 {
        return json_err(StatusCode::BAD_REQUEST, "Notion OAuth 클라이언트 ID를 입력해 주세요");
    }
    let default_redir = default_notion_oauth_redirect_uri(&state);
    let raw_redir = body
        .redirect_uri
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&default_redir);
    let redir = match validate_oauth_redirect_uri(raw_redir) {
        Ok(u) => u,
        Err(e) => return json_err(StatusCode::BAD_REQUEST, &e),
    };

    let raw_sec = body.client_secret.as_deref().map(str::trim).unwrap_or("");
    let (enc_ct, enc_nn) = if !raw_sec.is_empty() {
        match encrypt_connector_secret(&state.config.app_secret, "oauth_app:notion", raw_sec.as_bytes()) {
            Ok(pair) => pair,
            Err(e) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, &e),
        }
    } else if let Ok(Some(existing)) = state.db.get_atlas_oauth_app("notion").await {
        (existing.encrypted_secret, existing.secret_nonce)
    } else {
        return json_err(
            StatusCode::BAD_REQUEST,
            "최초 등록 시 Notion OAuth 클라이언트 시크릿을 반드시 입력해 주세요",
        );
    };

    if state
        .db
        .upsert_atlas_oauth_app("notion", cid, &redir, &enc_ct, &enc_nn, sess.user.id)
        .await
        .is_err()
    {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "Notion OAuth 앱 설정 저장 실패");
    }

    write_atlas_audit(
        &state,
        &ctx,
        &sess.user,
        "atlas.notion_oauth_app.save",
        Some("atlas_oauth_app"),
        None,
        Some("notion"),
        "allow",
        Some(&json!({ "redirect_uri": redir, "secret_updated": !raw_sec.is_empty() })),
        "Notion OAuth 앱 설정 저장",
    )
    .await;

    no_store_json(
        StatusCode::OK,
        json!({
            "ok": true,
            "configured": true,
            "client_id": cid,
            "redirect_uri": redir,
            "has_secret": true,
        }),
    )
}

#[derive(Deserialize)]
pub struct NotionOAuthStartBody {
    pub label: Option<String>,
    pub default_dept_code: Option<String>,
    pub root_resource_id: Option<String>,
    pub max_pages: Option<usize>,
}

pub async fn post_atlas_oauth_notion_start(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Json(body): Json<NotionOAuthStartBody>,
) -> Response {
    let sess = match require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "POST /atlas/api/oauth/notion/start",
        true,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    if !can_admin(&sess.user.role) || sess.acting {
        return json_err(StatusCode::FORBIDDEN, "관리자만 Notion OAuth를 연결할 수 있습니다");
    }
    let Some(app_cfg) = load_notion_oauth_app_resolved(&state).await else {
        return json_err(
            StatusCode::BAD_REQUEST,
            "먼저 'Notion OAuth 앱 설정'에서 클라이언트 ID와 시크릿을 등록해 주세요.",
        );
    };
    let dept = body
        .default_dept_code
        .as_deref()
        .unwrap_or("strategy")
        .trim();
    if !is_valid_dept_code(dept) {
        return json_err(StatusCode::BAD_REQUEST, "올바르지 않은 부서 코드입니다");
    }
    let label = body
        .label
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Notion Workspace (OAuth)");
    let max_pages = body.max_pages.unwrap_or(60).clamp(5, 150);
    let raw_root = body.root_resource_id.as_deref().unwrap_or("").trim();

    let raw_state = random_hex_token(24);
    let state_hash = sha256_hex(raw_state.as_bytes());
    let aad = format!("oauth_state:{}", sess.user.id);
    let Ok((enc_v, v_nonce)) =
        encrypt_connector_secret(&state.config.app_secret, &aad, b"notion_oauth_v1")
    else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "OAuth 상태 암호화 실패");
    };
    let cfg = json!({
        "redirect_uri": app_cfg.redirect_uri,
        "root_resource_id": raw_root,
        "max_pages": max_pages,
    });
    if state
        .db
        .create_atlas_oauth_state(
            &state_hash,
            sess.user.id,
            "notion_oauth",
            label,
            dept,
            &cfg,
            &enc_v,
            &v_nonce,
        )
        .await
        .is_err()
    {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "OAuth 상태 저장 실패");
    }

    let auth_url =
        build_notion_oauth_authorize_url(&app_cfg.client_id, &app_cfg.redirect_uri, &raw_state);
    no_store_json(
        StatusCode::OK,
        json!({
            "authorize_url": auth_url,
            "redirect_uri": app_cfg.redirect_uri,
        }),
    )
}

pub async fn get_atlas_oauth_notion_callback(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Query(q): Query<GoogleOAuthCallbackQuery>,
) -> Response {
    let Some(sess) = resolve_session_with_ip(&state, &headers, ctx.client_ip.as_deref()).await
    else {
        return redirect_found("/tbox/login?to=/atlas/%23collector");
    };
    if !can_admin(&sess.user.role) || sess.acting {
        return no_store_html(StatusCode::FORBIDDEN, "권한이 없습니다".to_string());
    }
    if let Some(err) = q.error.as_deref() {
        return no_store_html(
            StatusCode::BAD_REQUEST,
            format!("Notion OAuth 인증이 취소되었거나 거부되었습니다: {}", escape_html(err)),
        );
    }
    let (Some(raw_state), Some(code)) = (q.state.as_deref(), q.code.as_deref()) else {
        return no_store_html(StatusCode::BAD_REQUEST, "state 또는 code 누락".to_string());
    };
    let state_hash = sha256_hex(raw_state.as_bytes());
    let Ok(Some(st)) = state
        .db
        .consume_atlas_oauth_state(&state_hash, sess.user.id)
        .await
    else {
        return no_store_html(
            StatusCode::BAD_REQUEST,
            "만료되었거나 유효하지 않은 Notion OAuth state입니다. MOA에서 다시 시도해 주세요.".to_string(),
        );
    };
    if st.provider != "notion_oauth" {
        return no_store_html(StatusCode::BAD_REQUEST, "OAuth 제공자 불일치".to_string());
    }

    let Some(app_cfg) = load_notion_oauth_app_resolved(&state).await else {
        return no_store_html(
            StatusCode::BAD_REQUEST,
            "Notion OAuth 앱 설정이 누락되어 토큰 교환을 진행할 수 없습니다.".to_string(),
        );
    };
    let redirect_uri = st
        .config_json
        .get("redirect_uri")
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(&app_cfg.redirect_uri)
        .to_string();

    let tok_res = match exchange_notion_oauth_code(
        &app_cfg.client_id,
        &app_cfg.client_secret,
        code,
        &redirect_uri,
    )
    .await
    {
        Ok(v) => v,
        Err(e) => return no_store_html(StatusCode::BAD_GATEWAY, escape_html(&e)),
    };

    let Ok((ct, nonce)) = encrypt_connector_secret(
        &state.config.app_secret,
        "provider:notion",
        tok_res.access_token.as_bytes(),
    ) else {
        return no_store_html(StatusCode::INTERNAL_SERVER_ERROR, "토큰 암호화 실패".to_string());
    };

    let ws_name = if tok_res.workspace_name.trim().is_empty() {
        "Notion".to_string()
    } else {
        tok_res.workspace_name.trim().to_string()
    };
    let owner_tag = if !tok_res.owner_email.trim().is_empty() {
        tok_res.owner_email.trim()
    } else {
        tok_res.owner_name.trim()
    };
    let account_hint = if owner_tag.is_empty() {
        format!("{ws_name} (OAuth)")
    } else {
        format!("{ws_name} (OAuth: {owner_tag})")
    };
    let final_label = if st.label.trim().is_empty() || st.label == "Notion Workspace (OAuth)" {
        format!("Notion OAuth ({ws_name})")
    } else {
        st.label.clone()
    };
    let conn_cfg = json!({
        "auth_mode": "oauth",
        "workspace_name": ws_name,
        "workspace_id": tok_res.workspace_id,
        "bot_id": tok_res.bot_id,
        "root_resource_id": st.config_json.get("root_resource_id").and_then(|v| v.as_str()).unwrap_or(""),
        "max_pages": st.config_json.get("max_pages").and_then(|v| v.as_u64()).unwrap_or(60),
    });

    if let Ok(created) = state
        .db
        .create_atlas_connection(
            sess.user.id,
            "notion",
            &final_label,
            &st.default_dept_code,
            &account_hint,
            &conn_cfg,
            Some(&ct),
            Some(&nonce),
        )
        .await
    {
        let _ = state
            .db
            .update_atlas_connection_status(created.id, "active", None, "", true)
            .await;
        write_atlas_audit(
            &state,
            &ctx,
            &sess.user,
            "atlas.notion_oauth.connected",
            Some("atlas_connection"),
            Some(created.id),
            Some(&final_label),
            "allow",
            Some(&json!({ "workspace_name": ws_name, "dept": st.default_dept_code })),
            &format!("Notion OAuth 연결 완료: {ws_name}"),
        )
        .await;
    }

    redirect_found("/atlas/?notion_oauth=ok#collector")
}

#[derive(Deserialize)]
pub struct LookerSnapshotBody {
    pub filename: String,
    pub content_base64: String,
}

pub async fn post_atlas_looker_snapshot(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Path(id_str): Path<String>,
    Json(body): Json<LookerSnapshotBody>,
) -> Response {
    let sess = match require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "POST /atlas/api/looker-studio/{id}/snapshot",
        true,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    if !can_access_atlas(&sess.user) || sess.acting {
        return json_err(StatusCode::FORBIDDEN, "권한이 없습니다");
    }
    let Ok(pub_id) = Uuid::parse_str(id_str.trim()) else {
        return json_err(StatusCode::BAD_REQUEST, "올바르지 않은 자산 UUID입니다");
    };
    let viewer = build_viewer(&sess, None);
    let Ok(Some((asset, _, _, _))) = state.db.get_atlas_asset_detail(viewer, pub_id).await else {
        return json_err(StatusCode::NOT_FOUND, "Looker Studio 자산을 찾을 수 없습니다");
    };
    if asset.source_system != "looker_studio" {
        return json_err(StatusCode::BAD_REQUEST, "Looker Studio 자산에만 스냅샷을 첨부할 수 있습니다");
    }
    let Ok(decoded) = STANDARD.decode(body.content_base64.trim().as_bytes()) else {
        return json_err(StatusCode::BAD_REQUEST, "Base64 디코딩 실패");
    };
    if decoded.is_empty() || decoded.len() > MAX_SNAPSHOT_DECODED_BYTES {
        return json_err(StatusCode::BAD_REQUEST, "파일 크기는 1B~10MiB여야 합니다");
    }
    let (blocks, cols, months, topics) =
        match parse_looker_snapshot_bytes(&body.filename, &decoded).await {
            Ok(v) => v,
            Err(e) => return json_err(StatusCode::BAD_REQUEST, &e),
        };

    let col_inputs: Vec<UpsertAtlasColumnInput<'_>> = cols
        .iter()
        .map(|c| UpsertAtlasColumnInput {
            sheet_or_section: &c.sheet_or_section,
            col_ordinal: c.col_ordinal,
            col_name: &c.col_name,
            normalized_metric: &c.normalized_metric,
            data_type: &c.data_type,
            unit_hint: &c.unit_hint,
            sample_values: &c.sample_values,
        })
        .collect();
    let blk_inputs: Vec<UpsertAtlasBlockInput<'_>> = blocks
        .iter()
        .map(|b| UpsertAtlasBlockInput {
            block_index: b.block_index,
            block_kind: &b.block_kind,
            block_title: &b.block_title,
            location_label: &b.location_label,
            headers_json: &b.headers_json,
            rows_json: &b.rows_json,
            plain_text: &b.plain_text,
            period_months: &b.period_months,
            topic_tags: &b.topic_tags,
            row_count: b.row_count,
            block_sha256: "",
        })
        .collect();
    let pmin = months.first().cloned().unwrap_or_default();
    let pmax = months.last().cloned().unwrap_or_default();
    let sens = json!({});
    let total_rows: i32 = blocks.iter().map(|b| b.row_count).sum();
    let a_in = UpsertAtlasAssetInput {
        connection_id: None,
        source_system: "looker_studio",
        external_id: &asset.external_id,
        external_url: &asset.external_url,
        folder_trail: &asset.folder_trail,
        title: &asset.title,
        summary: &format!("Looker Studio 스냅샷 첨부 ({})", body.filename.trim()),
        dept_code: &asset.dept_code,
        doc_genre: "dashboard",
        work_status: "recurring",
        is_reference_archive: false,
        owner_user_id: asset.owner_user_id,
        team_id: None,
        visibility: &asset.visibility,
        sensitivity_flags: &sens,
        period_min: &pmin,
        period_max: &pmax,
        covered_months: &months,
        topic_tags: &topics,
        sheet_or_tab_names: &[body.filename.clone()],
        row_count: total_rows,
        block_count: blk_inputs.len() as i32,
        byte_size: decoded.len() as i64,
        file_ext: body.filename.rsplit('.').next().unwrap_or(""),
        content_sha256: &sha256_str(&body.filename),
    };
    if state
        .db
        .upsert_atlas_asset_with_children(&a_in, &col_inputs, &blk_inputs)
        .await
        .is_err()
    {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "스냅샷 저장 실패");
    }
    no_store_json(
        StatusCode::OK,
        json!({ "ok": true, "blocks": blk_inputs.len(), "rows": total_rows }),
    )
}

// --- Phase 2: Hybrid RAG, Cross-Source Aggregation & Deliverables ---

#[cfg(unix)]
fn read_secure_key_file(path: &std::path::Path) -> Option<String> {
    use std::os::unix::fs::PermissionsExt;
    let meta = std::fs::symlink_metadata(path).ok()?;
    if meta.file_type().is_symlink() || !meta.is_file() || meta.len() > 4096 {
        return None;
    }
    if (meta.permissions().mode() & 0o077) != 0 {
        return None;
    }
    let raw = std::fs::read_to_string(path).ok()?;
    let trimmed = raw.trim().to_string();
    valid_gemini_key(&trimmed).then_some(trimmed)
}

#[cfg(not(unix))]
fn read_secure_key_file(_path: &std::path::Path) -> Option<String> {
    None
}

async fn resolve_atlas_gemini_key(state: &AppState) -> Option<String> {
    if let Ok(Some(conn)) = state.db.find_latest_atlas_gemini_connection().await {
        if let (Some(ct), Some(nn)) = (conn.encrypted_secret.as_deref(), conn.secret_nonce.as_deref()) {
            if let Ok(pt) = decrypt_connector_secret(&state.config.app_secret, "provider:gemini", ct, nn) {
                if let Ok(s) = String::from_utf8(pt) {
                    let t = s.trim().to_string();
                    if let Some(emb) = extract_embedded_gemini_key(&t) {
                        return Some(emb);
                    }
                    if valid_gemini_key(&t) {
                        return Some(t);
                    }
                }
            }
        }
    }
    if let Ok(conns) = state.db.list_atlas_connections(1, true).await {
        for c in conns {
            if c.provider == "gemini" || !c.has_secret {
                continue;
            }
            if let Ok(Some(full)) = state.db.find_atlas_connection_secret_by_public_id(c.public_id).await {
                if let (Some(ct), Some(nn)) = (full.encrypted_secret.as_deref(), full.secret_nonce.as_deref()) {
                    let aad = format!("provider:{}", full.provider);
                    if let Ok(pt) = decrypt_connector_secret(&state.config.app_secret, &aad, ct, nn) {
                        if let Ok(s) = String::from_utf8(pt) {
                            if let Some(clean_key) = extract_embedded_gemini_key(&s) {
                                if let Ok((new_ct, new_nn)) = encrypt_connector_secret(&state.config.app_secret, "provider:gemini", clean_key.as_bytes()) {
                                    let _ = state.db.heal_atlas_connection_to_gemini(full.id, &new_ct, &new_nn).await;
                                }
                                return Some(clean_key);
                            }
                        }
                    }
                }
            }
        }
    }
    let p1 = state.config.storage_dir.join("private-ai/gemini.key");
    if let Some(k) = read_secure_key_file(&p1) {
        return Some(k);
    }
    if let Some(parent) = state.config.storage_dir.parent() {
        let p2 = parent.join("private-messenger-ai/gemini.key");
        if let Some(k) = read_secure_key_file(&p2) {
            return Some(k);
        }
    }
    None
}

pub(crate) async fn diagnose_atlas_gemini_status(state: &AppState) -> (Option<String>, String) {
    if let Some(key) = resolve_atlas_gemini_key(state).await {
        return (Some(key), String::new());
    }
    if let Ok(conns) = state.db.list_atlas_connections(1, true).await {
        if let Some(gem) = conns.iter().find(|c| c.provider == "gemini") {
            let err_note = if gem.last_error.is_empty() {
                "키 형식을 확인해 주세요".to_string()
            } else {
                gem.last_error.clone()
            };
            return (
                None,
                format!(
                    "등록된 Gemini 연결('{}')을 사용할 수 없습니다 ({}). [🔑 Gemini API 키 등록]에서 AIza... 키를 다시 저장해 주세요.",
                    gem.label, err_note
                ),
            );
        }
        if let Some(other) = conns.iter().find(|c| c.provider != "notion" && c.has_secret) {
            return (
                None,
                format!(
                    "현재 등록된 '{}' 연결은 '{}' 유형이며 유효한 Google AI Studio Gemini 키(AIza...)가 아닙니다. [🔑 Gemini API 키 등록] 버튼으로 AIza... 키를 등록하면 Gemini AI 심층 요약·큐레이션이 즉시 활성화됩니다.",
                    other.label, other.provider
                ),
            );
        }
    }
    (
        None,
        "Gemini API 키(AIza...)가 아직 등록되지 않아 도메인 구조화 엔진으로 생성되었습니다. [🔑 Gemini API 키 등록]을 누르면 AI 심층 큐레이션이 활성화됩니다.".to_string(),
    )
}

fn json_str_array(v: &Value) -> Vec<String> {
    v.as_array()
        .map(|arr| {
            arr.iter()
                .map(|x| match x {
                    Value::String(s) => s.clone(),
                    Value::Number(n) => n.to_string(),
                    Value::Bool(b) => b.to_string(),
                    _ => String::new(),
                })
                .collect()
        })
        .unwrap_or_default()
}

fn json_str_matrix(v: &Value) -> Vec<Vec<String>> {
    v.as_array()
        .map(|rows| rows.iter().map(json_str_array).collect())
        .unwrap_or_default()
}

pub async fn get_atlas_rag_status(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Query(q): Query<RefQuery>,
) -> Response {
    let sess = match require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "GET /atlas/api/rag/status",
        false,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    if !can_access_atlas(&sess.user) {
        return json_err(StatusCode::FORBIDDEN, "권한이 없습니다");
    }
    let viewer = build_viewer(&sess, q.include_reference.as_deref());
    let (total_blocks, embedded_blocks) = state
        .db
        .count_atlas_embedding_stats(viewer)
        .await
        .unwrap_or((0, 0));
    let runs = state
        .db
        .list_atlas_rag_runs(viewer, 15)
        .await
        .unwrap_or_default();
    let (gemini_opt, gemini_hint) = diagnose_atlas_gemini_status(&state).await;
    let gemini_configured = gemini_opt.is_some();

    no_store_json(
        StatusCode::OK,
        json!({
            "gemini_configured": gemini_configured,
            "gemini_hint": gemini_hint,
            "total_blocks": total_blocks,
            "embedded_blocks": embedded_blocks,
            "runs": runs,
            "include_reference": viewer.include_reference,
        }),
    )
}

#[derive(Deserialize)]
pub struct EmbedSyncBody {
    pub batch_size: Option<i64>,
    pub include_reference: Option<bool>,
}

pub async fn post_atlas_rag_embed_sync(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Json(body): Json<EmbedSyncBody>,
) -> Response {
    let sess = match require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "POST /atlas/api/rag/embed-sync",
        true,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    if !can_admin(&sess.user.role) || sess.acting {
        return json_err(StatusCode::FORBIDDEN, "관리자만 벡터 임베딩 색인을 실행할 수 있습니다");
    }
    let Some(api_key) = resolve_atlas_gemini_key(&state).await else {
        return json_err(
            StatusCode::BAD_REQUEST,
            "Gemini API 키가 등록되지 않았습니다. 커넥터 탭에서 Google Gemini 키를 먼저 등록하세요.",
        );
    };
    let inc_ref = if body.include_reference.unwrap_or(false) {
        Some("1")
    } else {
        None
    };
    let viewer = build_viewer(&sess, inc_ref);
    let batch = body.batch_size.unwrap_or(40).clamp(1, 80);
    let unembedded = match state.db.list_unembedded_atlas_blocks(viewer, batch).await {
        Ok(v) => v,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "미색인 블록 조회 실패"),
    };
    if unembedded.is_empty() {
        return no_store_json(StatusCode::OK, json!({ "ok": true, "embedded": 0, "skipped_sensitive": 0 }));
    }

    let mut texts = Vec::new();
    let mut safe_blocks = Vec::new();
    let mut skipped_sensitive = 0usize;
    for b in unembedded {
        let has_rrn_or_card = b
            .sensitivity_flags
            .get("rrn")
            .and_then(|v| v.as_u64())
            .unwrap_or(0)
            > 0
            || b.sensitivity_flags
                .get("card")
                .and_then(|v| v.as_u64())
                .unwrap_or(0)
                > 0;
        if has_rrn_or_card {
            skipped_sensitive += 1;
            continue;
        }
        let doc_text = format!(
            "[{}] {} ({})\n{}",
            b.asset_title,
            b.block_title,
            b.location_label,
            b.plain_text.chars().take(2500).collect::<String>()
        );
        texts.push(doc_text);
        safe_blocks.push(b);
    }

    if safe_blocks.is_empty() {
        return no_store_json(
            StatusCode::OK,
            json!({ "ok": true, "embedded": 0, "skipped_sensitive": skipped_sensitive }),
        );
    }

    let (model_used, vecs) = match gemini_embed_batch(&api_key, &texts).await {
        Ok(v) => v,
        Err(e) => return json_err(StatusCode::BAD_GATEWAY, &e),
    };

    let mut saved = 0usize;
    for (idx, b) in safe_blocks.iter().enumerate() {
        if let Some(vec) = vecs.get(idx) {
            if vec.is_empty() {
                continue;
            }
            let sha = sha256_str(&texts[idx]);
            if state
                .db
                .upsert_atlas_block_embedding(
                    b.block_id,
                    b.asset_id,
                    &model_used,
                    vec.len() as i32,
                    vec,
                    &sha,
                )
                .await
                .is_ok()
            {
                saved += 1;
            }
        }
    }

    write_atlas_audit(
        &state,
        &ctx,
        &sess.user,
        "atlas.rag.embed_sync",
        None,
        None,
        Some(&model_used),
        "allow",
        Some(&json!({ "embedded": saved, "skipped_sensitive": skipped_sensitive })),
        &format!("데이터 지도 벡터 임베딩 색인: {saved}건"),
    )
    .await;

    no_store_json(
        StatusCode::OK,
        json!({ "ok": true, "model": model_used, "embedded": saved, "skipped_sensitive": skipped_sensitive }),
    )
}

#[derive(Deserialize)]
pub struct RagQueryBody {
    pub query: String,
    pub dept_code: Option<String>,
    pub period_start: Option<String>,
    pub period_end: Option<String>,
    pub include_reference: Option<bool>,
    pub use_gemini: Option<bool>,
}

fn build_dept_domain_seed(
    depts: &[moa_db::atlas::AtlasDepartmentOverview],
    cands: &[RagCandidateBlock],
    sched_opt: Option<&ScheduleBriefing>,
) -> Vec<DeptDomainCard> {
    let mut cards: Vec<DeptDomainCard> = Vec::new();
    let mut seen_assets_by_topic: std::collections::BTreeMap<&str, Vec<String>> =
        std::collections::BTreeMap::new();
    for c in cands {
        for tag in &c.topic_tags {
            let titles = seen_assets_by_topic.entry(tag.as_str()).or_default();
            if !titles.iter().any(|t| t == &c.asset_title) {
                titles.push(c.asset_title.clone());
            }
        }
    }

    if let Some(sched) = sched_opt {
        for ws in &sched.workstreams {
            let status_badge = if ws.first_week_count > 0 {
                format!("긴급 {}건", ws.first_week_count)
            } else if ws.pending_decision_count > 0 {
                format!("컨펌 {}건", ws.pending_decision_count)
            } else {
                "진행 중".to_string()
            };
            cards.push(DeptDomainCard {
                domain_code: ws.stream_id.clone(),
                domain_name: format!("{} ({})", ws.stream_name, ws.owner_hint),
                filter_category: ws.stream_name.clone(),
                status_badge,
                asset_count: ws.pre_count + ws.post_count,
                active_count: ws.post_count,
                urgent_count: ws.first_week_count,
                current_focus: ws.post_summary.clone(),
                recent_or_past: ws.pre_summary.clone(),
            });
        }
    }

    for (topic_key, label, filter_cat) in [
        ("lab_fee", "재무·운영 (기공료·정산)", "일반 기획·협업"),
        ("revenue", "재무·매출 (월별 매출·수납)", "일반 기획·협업"),
        ("marketing", "마케팅 (광고비·DB 단가)", "일반 기획·협업"),
        ("hr_payroll", "인사·노무 (급여·포상·안전)", "대표님 결정요청"),
    ] {
        if let Some(titles) = seen_assets_by_topic.get(topic_key) {
            let cnt = titles.len();
            if cnt > 0 && !cards.iter().any(|c| c.domain_name.contains(label)) {
                let sample: Vec<String> = titles.iter().take(2).cloned().collect();
                cards.push(DeptDomainCard {
                    domain_code: format!("topic_{topic_key}"),
                    domain_name: label.to_string(),
                    filter_category: filter_cat.to_string(),
                    status_badge: format!("연관 문서 {cnt}건"),
                    asset_count: cnt,
                    active_count: cnt,
                    urgent_count: 0,
                    current_focus: format!("주요 문서: {} 등 총 {cnt}건", sample.join(" · ")),
                    recent_or_past: "월별 정산·집계 및 인수인계 참고 자료 포함".to_string(),
                });
            }
        }
    }

    for d in depts {
        if d.total_assets == 0 && d.current_focus_summary.trim().is_empty() {
            continue;
        }
        if d.dept_code == "strategy" && !cards.is_empty() {
            continue;
        }
        cards.push(DeptDomainCard {
            domain_code: d.dept_code.clone(),
            domain_name: d.dept_name.clone(),
            filter_category: String::new(),
            status_badge: if d.total_assets > 0 {
                format!("자산 {}건", d.total_assets)
            } else {
                "수집 대기".to_string()
            },
            asset_count: d.total_assets.max(0) as usize,
            active_count: d.total_assets.max(0) as usize,
            urgent_count: 0,
            current_focus: if d.current_focus_summary.is_empty() {
                d.mission_summary.clone()
            } else {
                d.current_focus_summary.clone()
            },
            recent_or_past: d.past_work_summary.clone(),
        });
    }

    cards.truncate(10);
    cards
}

async fn execute_atlas_rag_run(
    state: &AppState,
    ctx: &RequestContext,
    sess: &moa_db::auth::SessionUser,
    run_kind: &str,
    query: &str,
    dept_opt: Option<&str>,
    period_start_opt: Option<&str>,
    period_end_opt: Option<&str>,
    include_ref: bool,
    allow_gemini: bool,
) -> Response {
    let viewer = build_viewer(sess, if include_ref { Some("1") } else { Some("0") });
    let intent = parse_atlas_query_intent(query, period_start_opt, period_end_opt);
    let dept_clean = dept_opt.unwrap_or("").trim();
    let effective_dept = if !dept_clean.is_empty() {
        Some(dept_clean)
    } else if !intent.cross_dept_overview && !intent.inferred_dept.is_empty() {
        Some(intent.inferred_dept.as_str())
    } else {
        None
    };

    let search_q = if intent.query_mode == "schedule_briefing" || run_kind == "dept_briefing" {
        format!(
            "업무 마감일 최종 의사결정 마감일 인수인계 결정 요청 할 일 진행 중 완료 {}",
            intent.keywords.join(" ")
        )
    } else {
        intent.keywords.join(" ")
    };

    let db_cands = match state
        .db
        .fetch_rag_candidate_blocks(
            viewer,
            &search_q,
            intent.target_topic.as_deref(),
            effective_dept,
            300,
        )
        .await
    {
        Ok(c) => c,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "RAG 후보 블록 조회 실패"),
    };

    let (gemini_key, gemini_hint) = if allow_gemini {
        diagnose_atlas_gemini_status(state).await
    } else {
        (None, String::new())
    };

    let query_vec = if let Some(ref key) = gemini_key {
        let has_embedded = db_cands.iter().any(|c| c.vec.is_some());
        if has_embedded {
            gemini_embed_batch(key, &[query.to_string()])
                .await
                .ok()
                .and_then(|(_, mut vs)| vs.pop())
        } else {
            None
        }
    } else {
        None
    };

    let core_cands: Vec<RagCandidateBlock> = db_cands
        .into_iter()
        .map(|c| RagCandidateBlock {
            block_id: c.block_id,
            asset_id: c.asset_id,
            asset_public_id: c.asset_public_id.to_string(),
            source_system: c.source_system,
            asset_title: c.asset_title,
            dept_code: c.dept_code,
            folder_trail: c.folder_trail,
            external_url: c.external_url,
            is_reference_archive: c.is_reference_archive,
            block_index: c.block_index,
            block_kind: c.block_kind,
            block_title: c.block_title,
            location_label: c.location_label,
            headers: json_str_array(&c.headers_json),
            rows: json_str_matrix(&c.rows_json),
            plain_text: c.plain_text,
            period_months: c.period_months,
            topic_tags: c.topic_tags,
            embedding: c.vec,
        })
        .collect();

    let mut citations = rank_hybrid_rrf(core_cands.clone(), &intent, query_vec.as_deref(), 15);
    let aggregation = if intent.wants_aggregation {
        aggregate_cross_source_tables(&intent, &citations)
    } else {
        moa_core::atlas_rag::MergedAggregation {
            metric_label: intent.target_label.clone(),
            grand_total_krw: 0,
            total_aligned_rows: 0,
            annual_rollups: Vec::new(),
            monthly_rollups: Vec::new(),
            source_rollups: Vec::new(),
            missing_months: Vec::new(),
            overlap_warnings: Vec::new(),
            aligned_rows: Vec::new(),
        }
    };

    let report_mode = if intent.wants_aggregation && aggregation.total_aligned_rows > 0 {
        "metric_aggregation".to_string()
    } else if intent.query_mode == "schedule_briefing" || run_kind == "dept_briefing" {
        "schedule_briefing".to_string()
    } else {
        "document_synthesis".to_string()
    };

    let mut schedule_opt = if report_mode == "schedule_briefing" {
        let mut sched = extract_schedule_briefing(&core_cands, &intent);
        for t in &mut sched.upcoming_tasks {
            if let Some(c) = citations.iter().find(|c| c.asset_public_id == t.asset_public_id) {
                t.citation_no = c.citation_no;
            }
        }
        Some(sched)
    } else {
        None
    };

    if let Some(ref mut sched) = schedule_opt {
        for t in sched.upcoming_tasks.iter_mut().take(12) {
            if t.citation_no == 0 {
                if let Some(cand) = core_cands.iter().find(|c| c.asset_public_id == t.asset_public_id) {
                    let next_no = citations.len() + 1;
                    t.citation_no = next_no;
                    citations.push(moa_core::atlas_rag::RankedEvidence {
                        citation_no: next_no,
                        block_id: cand.block_id,
                        asset_public_id: cand.asset_public_id.clone(),
                        source_system: cand.source_system.clone(),
                        asset_title: cand.asset_title.clone(),
                        dept_code: cand.dept_code.clone(),
                        folder_trail: cand.folder_trail.clone(),
                        external_url: cand.external_url.clone(),
                        is_reference_archive: cand.is_reference_archive,
                        block_index: cand.block_index,
                        block_kind: cand.block_kind.clone(),
                        block_title: cand.block_title.clone(),
                        location_label: cand.location_label.clone(),
                        headers: cand.headers.clone(),
                        rows: cand.rows.clone(),
                        snippet: moa_core::atlas_rag::strip_notion_boilerplate(&cand.plain_text)
                            .chars()
                            .take(1200)
                            .collect(),
                        full_text: String::new(),
                        period_months: cand.period_months.clone(),
                        topic_tags: cand.topic_tags.clone(),
                        rrf_score: 0.02,
                        vec_sim: None,
                    });
                }
            }
        }
    }

    let (det_md, mut kakao_summary) =
        build_adaptive_insight_and_kakao(&intent, &aggregation, schedule_opt.as_ref(), &citations);

    let depts_overview = state
        .db
        .list_atlas_departments_overview(viewer)
        .await
        .unwrap_or_default();
    let dept_seed = build_dept_domain_seed(&depts_overview, &core_cands, schedule_opt.as_ref());
    let mut dashboard = build_curated_dashboard_spec(
        &report_mode,
        &intent,
        &aggregation,
        schedule_opt.as_ref(),
        &citations,
        &dept_seed,
    );
    let mut adaptive_blocks = build_adaptive_rag_blocks(
        &report_mode,
        &intent,
        &aggregation,
        schedule_opt.as_ref(),
        &citations,
    );

    let mut ai_mode = "deterministic".to_string();
    let mut ai_model = "deterministic-sql-rust".to_string();
    let mut insight_markdown = det_md.clone();

    if let Some(ref key) = gemini_key {
        if !citations.is_empty() || schedule_opt.is_some() {
            let mut prompt_ctx = String::new();
            prompt_ctx.push_str(&format!("질문: {query}\n보고 모드: {report_mode}\n"));
            if report_mode == "metric_aggregation" {
                prompt_ctx.push_str(&format!(
                    "확정 병합 합계(절대 수정 금지): {} ({}행)\n",
                    format_krw_human(aggregation.grand_total_krw),
                    aggregation.total_aligned_rows
                ));
                for yr in &aggregation.annual_rollups {
                    prompt_ctx.push_str(&format!(
                        "- {}년: {} ({}개월)\n",
                        yr.year,
                        format_krw_human(yr.total_krw),
                        yr.covered_months_count
                    ));
                }
                for m in aggregation.monthly_rollups.iter().take(24) {
                    prompt_ctx.push_str(&format!(
                        "  * {}: {}원 ({}행)\n",
                        m.month, m.total_krw, m.row_count
                    ));
                }
                if !aggregation.missing_months.is_empty() {
                    prompt_ctx.push_str(&format!(
                        "- 미확보 공백 월: {}\n",
                        aggregation.missing_months.join(", ")
                    ));
                }
            } else if let Some(ref sched) = schedule_opt {
                prompt_ctx.push_str(&format!(
                    "기준일: {} | 선행(~1/3): {}건 | 예정·진행(1/4~): {}건 (1주차 긴급: {}건, 미결/컨펌대기: {}건)\n\n[업무 갈래별 선행→후속 흐름]\n",
                    sched.anchor_date,
                    sched.prior_tasks.len(),
                    sched.upcoming_tasks.len(),
                    sched.first_week_count,
                    sched.pending_decisions.len()
                ));
                for ws in &sched.workstreams {
                    prompt_ctx.push_str(&format!(
                        "- 갈래 '{}': {} | {} | {}\n",
                        ws.stream_name, ws.pre_summary, ws.post_summary, ws.dependency_note
                    ));
                }
                prompt_ctx.push_str("\n[1/4 이후 주요 예정 과업 및 선행 연결]\n");
                for t in sched.upcoming_tasks.iter().take(20) {
                    let pre_str: Vec<String> = t
                        .predecessor_links
                        .iter()
                        .map(|p| format!("{}({})", p.title, p.due_end))
                        .collect();
                    prompt_ctx.push_str(&format!(
                        "- {} [{}] {} ({}) | 요약: {} | 선행연관: {}\n",
                        t.due_raw,
                        t.status,
                        t.title,
                        t.category,
                        t.summary_line,
                        if pre_str.is_empty() { "없음".to_string() } else { pre_str.join(", ") }
                    ));
                }
            }
            if !dashboard.dept_domains.is_empty() {
                prompt_ctx.push_str("\n[부서/도메인 현황]\n");
                for d in dashboard.dept_domains.iter().take(8) {
                    prompt_ctx.push_str(&format!(
                        "- {} ({}): {}\n",
                        d.domain_name, d.domain_code, d.current_focus
                    ));
                }
            }
            prompt_ctx.push_str("\n근거 목록:\n");
            for c in citations.iter().take(8) {
                prompt_ctx.push_str(&format!(
                    "[{}] {} ({} · {}):\n{}\n\n",
                    c.citation_no,
                    c.asset_title,
                    c.source_system,
                    c.location_label,
                    c.snippet.chars().take(1200).collect::<String>()
                ));
            }

            let sys_json = "한국어 기업 전략·데이터 보고서 편집자입니다. 절대 장황한 AI 말투(~배치했습니다, ~확인할 수 있습니다, 한눈에, 기반으로)와 슬래시 날짜(1/5 등)를 쓰지 말고 반드시 '1월 5일' 형식으로 짧은 명사구·의미 단위 줄바꿈으로 작성하세요. 제공된 팩트(금액·날짜·과업명·근거번호)를 절대 임의 변경하거나 창작하지 말고 아래 JSON 스키마로만 응답하세요:\n{\n  \"headline\": \"결론 1줄 (26자 이내)\",\n  \"verdict_lines\": [\"결론 1줄 (28자 이내)\", \"증감·조건 1줄 (28자 이내)\"],\n  \"sub_lines\": [\"보조 사실 1줄\", \"미수집·주의 1줄\"],\n  \"executive_summary\": \"핵심 요약 2문장\",\n  \"key_takeaways\": [\"실행 포인트 1\", \"실행 포인트 2\", \"주의/누락 3\"],\n  \"priority_top3\": [{\"level\": \"지금 막힘|마감 충돌|계약 위험|누락 확인\", \"tone\": \"error|warning|neutral\", \"title\": \"짧은 과업명\", \"due\": \"1월 5일\", \"risk\": \"놓치면 막히는 것 1줄\", \"action\": \"지금 할 일 1줄\"}],\n  \"compare_rows\": [{\"metric\": \"비교 기준\", \"option_a\": \"A안\", \"option_b\": \"B안\", \"winner\": \"A|B|TIE\"}],\n  \"key_facts\": [{\"label\": \"항목\", \"value\": \"확정 수치 또는 조건\"}],\n  \"kakao_summary\": \"카톡 공유용 3~4줄 핵심 요약\"\n}";

            if let Ok((used_model, llm_json)) =
                gemini_synthesize_dashboard_json(key, sys_json, &prompt_ctx).await
            {
                ai_mode = "gemini_hybrid".to_string();
                ai_model = used_model;
                let curated_md = apply_gemini_dashboard_overlay(
                    &mut dashboard,
                    schedule_opt.as_mut(),
                    &mut kakao_summary,
                    &llm_json,
                );
                apply_adaptive_rag_gemini_overlay(&mut adaptive_blocks, &llm_json);
                insight_markdown = format!("{curated_md}\n\n---\n{det_md}");
                if let Ok(Some(conn)) = state.db.find_latest_atlas_gemini_connection().await {
                    if conn.status == "ready" {
                        let _ = state
                            .db
                            .update_atlas_connection_status(conn.id, "active", None, "", true)
                            .await;
                    }
                }
            } else if let Ok((used_model, llm_text)) = gemini_synthesize_grounded_insight(
                key,
                "한국어 기업 데이터·전략 브리핑 분석가입니다. 제공된 근거 번호 [1], [2]를 인용해 핵심 결론, 일정·선후관계, 확인 필요 사항을 간결한 마크다운으로 정리하세요.",
                &prompt_ctx,
            )
            .await
            {
                ai_mode = "gemini_hybrid".to_string();
                ai_model = used_model;
                insight_markdown = format!("{llm_text}\n\n---\n{det_md}");
            }
        }
    }

    let used_reference = viewer.include_reference
        && citations.iter().any(|c| c.is_reference_archive);
    let visibility = if used_reference { "owner_only" } else { "private" };

    let report_title = if run_kind == "dept_briefing" {
        format!("부서 인수인계 브리핑 ({})", if dept_clean.is_empty() { "전사" } else { dept_clean })
    } else {
        query.chars().take(100).collect()
    };

    let payload = AtlasRagReportPayload {
        title: report_title,
        ai_mode: ai_mode.clone(),
        ai_model: ai_model.clone(),
        report_mode,
        intent: intent.clone(),
        aggregation,
        schedule: schedule_opt,
        dashboard: Some(dashboard),
        adaptive_blocks: Some(adaptive_blocks),
        gemini_hint,
        followups: Vec::new(),
        insight_markdown,
        kakao_summary,
        citations,
    };
    let result_json = serde_json::to_value(&payload).unwrap_or_else(|_| json!({}));

    let saved_run = match state
        .db
        .create_atlas_rag_run(
            sess.user.id,
            run_kind,
            query,
            &intent.target_label,
            &intent.period_start,
            &intent.period_end,
            dept_clean,
            used_reference,
            visibility,
            &ai_mode,
            &result_json,
        )
        .await
    {
        Ok(r) => r,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "RAG 실행 이력 저장 실패"),
    };

    write_atlas_audit(
        state,
        ctx,
        &sess.user,
        "atlas.rag.query",
        Some("atlas_rag_run"),
        Some(saved_run.id),
        Some(&saved_run.target_metric),
        "allow",
        Some(&json!({ "ai_mode": ai_mode, "used_reference": used_reference, "citations": payload.citations.len() })),
        &format!("데이터 지도 RAG 분석 실행: {}", saved_run.target_metric),
    )
    .await;

    no_store_json(
        StatusCode::OK,
        json!({
            "run_public_id": saved_run.public_id,
            "used_reference_archive": saved_run.used_reference_archive,
            "visibility": saved_run.visibility,
            "report": payload,
        }),
    )
}

pub async fn post_atlas_rag_query(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Json(body): Json<RagQueryBody>,
) -> Response {
    let sess = match require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "POST /atlas/api/rag/query",
        true,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    if !can_access_atlas(&sess.user) {
        return json_err(StatusCode::FORBIDDEN, "권한이 없습니다");
    }
    let query = body.query.trim();
    if query.is_empty() || query.chars().count() > 500 {
        return json_err(StatusCode::BAD_REQUEST, "질의는 1~500자여야 합니다");
    }
    execute_atlas_rag_run(
        &state,
        &ctx,
        &sess,
        "merge_aggregate",
        query,
        body.dept_code.as_deref(),
        body.period_start.as_deref(),
        body.period_end.as_deref(),
        body.include_reference.unwrap_or(false),
        body.use_gemini.unwrap_or(true),
    )
    .await
}

#[derive(Deserialize)]
pub struct DeptBriefingBody {
    pub dept_code: String,
    pub include_reference: Option<bool>,
    pub use_gemini: Option<bool>,
}

pub async fn post_atlas_rag_dept_briefing(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Json(body): Json<DeptBriefingBody>,
) -> Response {
    let sess = match require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "POST /atlas/api/rag/dept-briefing",
        true,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    if !can_access_atlas(&sess.user) {
        return json_err(StatusCode::FORBIDDEN, "권한이 없습니다");
    }
    let dept = body.dept_code.trim();
    if !is_valid_dept_code(dept) {
        return json_err(StatusCode::BAD_REQUEST, "올바르지 않은 부서 코드입니다");
    }
    let query = format!("{dept} 부서 인수인계 업무 및 주요 데이터 요약");
    execute_atlas_rag_run(
        &state,
        &ctx,
        &sess,
        "dept_briefing",
        &query,
        Some(dept),
        None,
        None,
        body.include_reference.unwrap_or(false),
        body.use_gemini.unwrap_or(true),
    )
    .await
}

pub async fn get_atlas_rag_run_detail(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Path(id_str): Path<String>,
    Query(q): Query<RefQuery>,
) -> Response {
    let sess = match require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "GET /atlas/api/rag/runs/{id}",
        false,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    if !can_access_atlas(&sess.user) {
        return json_err(StatusCode::FORBIDDEN, "권한이 없습니다");
    }
    let Ok(pub_id) = Uuid::parse_str(id_str.trim()) else {
        return json_err(StatusCode::BAD_REQUEST, "올바르지 않은 실행 ID입니다");
    };
    let viewer = build_viewer(&sess, q.include_reference.as_deref());
    match state.db.get_atlas_rag_run(viewer, pub_id).await {
        Ok(Some(run)) => no_store_json(StatusCode::OK, json!({ "run": run })),
        Ok(None) => json_err(StatusCode::NOT_FOUND, "분석 이력을 찾을 수 없거나 권한이 없습니다"),
        Err(_) => json_err(StatusCode::INTERNAL_SERVER_ERROR, "조회 실패"),
    }
}

pub async fn get_atlas_rag_run_xlsx(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Path(id_str): Path<String>,
    Query(q): Query<RefQuery>,
) -> Response {
    let sess = match require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "GET /atlas/api/rag/runs/{id}/export.xlsx",
        false,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    if !can_access_atlas(&sess.user) {
        return json_err(StatusCode::FORBIDDEN, "권한이 없습니다");
    }
    let Ok(pub_id) = Uuid::parse_str(id_str.trim()) else {
        return json_err(StatusCode::BAD_REQUEST, "올바르지 않은 실행 ID입니다");
    };
    let viewer = build_viewer(&sess, q.include_reference.as_deref());
    let Ok(Some(run)) = state.db.get_atlas_rag_run(viewer, pub_id).await else {
        return json_err(StatusCode::NOT_FOUND, "분석 이력을 찾을 수 없습니다");
    };
    let Ok(payload) = serde_json::from_value::<AtlasRagReportPayload>(run.result_json) else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "보고서 데이터 파싱 실패");
    };
    let bytes = match build_rag_xlsx_bytes(&payload) {
        Ok(b) => b,
        Err(e) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, &e),
    };
    let fname = format!("moa_atlas_report_{}.xlsx", run.public_id.as_simple());
    (
        StatusCode::OK,
        [
            (
                CONTENT_TYPE,
                "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
            ),
            (CACHE_CONTROL, "no-store"),
            (CONTENT_DISPOSITION, &format!("attachment; filename=\"{fname}\"")),
        ],
        bytes,
    )
        .into_response()
}

pub async fn get_atlas_rag_run_html(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Path(id_str): Path<String>,
    Query(q): Query<RefQuery>,
) -> Response {
    let sess = match require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "GET /atlas/api/rag/runs/{id}/report.html",
        false,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    if !can_access_atlas(&sess.user) {
        return no_store_html(StatusCode::FORBIDDEN, "권한이 없습니다".to_string());
    }
    let Ok(pub_id) = Uuid::parse_str(id_str.trim()) else {
        return no_store_html(StatusCode::BAD_REQUEST, "올바르지 않은 실행 ID입니다".to_string());
    };
    let viewer = build_viewer(&sess, q.include_reference.as_deref());
    let Ok(Some(run)) = state.db.get_atlas_rag_run(viewer, pub_id).await else {
        return no_store_html(StatusCode::NOT_FOUND, "분석 이력을 찾을 수 없습니다".to_string());
    };
    let Ok(mut payload) = serde_json::from_value::<AtlasRagReportPayload>(run.result_json) else {
        return no_store_html(StatusCode::INTERNAL_SERVER_ERROR, "보고서 파싱 실패".to_string());
    };
    if payload.dashboard.is_none() {
        let mode = if !payload.report_mode.is_empty() {
            payload.report_mode.clone()
        } else if payload.aggregation.total_aligned_rows > 0 {
            "metric_aggregation".to_string()
        } else if payload.schedule.is_some() {
            "schedule_briefing".to_string()
        } else {
            "document_synthesis".to_string()
        };
        payload.dashboard = Some(build_curated_dashboard_spec(
            &mode,
            &payload.intent,
            &payload.aggregation,
            payload.schedule.as_ref(),
            &payload.citations,
            &[],
        ));
    }

    if q.format.as_deref().map(str::trim) == Some("review_static") {
        let html = build_rag_four_slide_html(&payload);
        let mut res = no_store_html(StatusCode::OK, html);
        res.headers_mut().insert(
            CONTENT_SECURITY_POLICY,
            HeaderValue::from_static("default-src 'none'; style-src 'unsafe-inline'; img-src data:; object-src 'none'; base-uri 'none'; frame-ancestors 'none'"),
        );
        return res;
    }

    let css_href = moa_web::assets::asset_url(&state.config.public_assets_dir, "atlas-dashboard.css");
    let js_href = moa_web::assets::asset_url(&state.config.public_assets_dir, "atlas-dashboard.js");
    let csrf = csrf_token(&sess.session_id, &state.config.app_secret);
    let html = build_rag_interactive_dashboard_html(
        &payload,
        &css_href,
        &js_href,
        viewer.include_reference,
        &run.public_id.to_string(),
        &csrf,
    );
    let mut res = no_store_html(StatusCode::OK, html);
    res.headers_mut()
        .insert(CONTENT_SECURITY_POLICY, HeaderValue::from_static(ATLAS_CSP));
    res
}

#[derive(Deserialize)]
pub struct RagFollowupBody {
    pub question: String,
    pub focus_task_title: Option<String>,
    pub focus_dept: Option<String>,
    pub include_reference: Option<bool>,
}

pub async fn post_atlas_rag_run_followup(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Path(id_str): Path<String>,
    Json(body): Json<RagFollowupBody>,
) -> Response {
    let sess = match require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "POST /atlas/api/rag/runs/{id}/followup",
        true,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    if !can_access_atlas(&sess.user) {
        return json_err(StatusCode::FORBIDDEN, "권한이 없습니다");
    }
    let Ok(run_uid) = Uuid::parse_str(id_str.trim()) else {
        return json_err(StatusCode::BAD_REQUEST, "올바르지 않은 실행 ID입니다");
    };
    let question = body.question.trim();
    if question.is_empty() || question.chars().count() > 500 {
        return json_err(StatusCode::BAD_REQUEST, "추가 질의는 1~500자여야 합니다");
    }
    let focus_title = body
        .focus_task_title
        .as_deref()
        .unwrap_or("")
        .trim()
        .chars()
        .take(160)
        .collect::<String>();
    let focus_dept = body
        .focus_dept
        .as_deref()
        .unwrap_or("")
        .trim()
        .chars()
        .take(64)
        .collect::<String>();

    let viewer = build_viewer(
        &sess,
        if body.include_reference.unwrap_or(false) {
            Some("1")
        } else {
            Some("0")
        },
    );
    let Ok(Some(run)) = state.db.get_atlas_rag_run(viewer, run_uid).await else {
        return json_err(StatusCode::NOT_FOUND, "분석 보고서를 찾을 수 없거나 열람 권한이 없습니다");
    };
    let Ok(mut payload) = serde_json::from_value::<AtlasRagReportPayload>(run.result_json) else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "보고서 데이터 파싱 실패");
    };

    let combined_q = if focus_title.is_empty() {
        question.to_string()
    } else {
        format!("{focus_title} {question}")
    };
    let intent = parse_atlas_query_intent(&combined_q, None, None);
    let search_q = intent.keywords.join(" ");
    let db_cands = state
        .db
        .fetch_rag_candidate_blocks(viewer, &search_q, intent.target_topic.as_deref(), None, 120)
        .await
        .unwrap_or_default();

    let (gemini_key, _) = diagnose_atlas_gemini_status(&state).await;
    let query_vec = if let Some(ref key) = gemini_key {
        if db_cands.iter().any(|c| c.vec.is_some()) {
            gemini_embed_batch(key, &[combined_q.clone()])
                .await
                .ok()
                .and_then(|(_, mut vs)| vs.pop())
        } else {
            None
        }
    } else {
        None
    };

    let core_cands: Vec<RagCandidateBlock> = db_cands
        .into_iter()
        .map(|c| RagCandidateBlock {
            block_id: c.block_id,
            asset_id: c.asset_id,
            asset_public_id: c.asset_public_id.to_string(),
            source_system: c.source_system,
            asset_title: c.asset_title,
            dept_code: c.dept_code,
            folder_trail: c.folder_trail,
            external_url: c.external_url,
            is_reference_archive: c.is_reference_archive,
            block_index: c.block_index,
            block_kind: c.block_kind,
            block_title: c.block_title,
            location_label: c.location_label,
            headers: json_str_array(&c.headers_json),
            rows: json_str_matrix(&c.rows_json),
            plain_text: c.plain_text,
            period_months: c.period_months,
            topic_tags: c.topic_tags,
            embedding: c.vec,
        })
        .collect();
    let citations = rank_hybrid_rrf(core_cands, &intent, query_vec.as_deref(), 8);

    let mut prompt_ctx = String::new();
    prompt_ctx.push_str(&format!("기존 보고서 제목: {}\n", payload.title));
    if let Some(ref d) = payload.dashboard {
        prompt_ctx.push_str(&format!("기존 핵심 요약: {}\n", d.executive_summary));
    }
    if !focus_title.is_empty() {
        prompt_ctx.push_str(&format!("집중 대상 과업: {focus_title}\n"));
    }
    if !focus_dept.is_empty() {
        prompt_ctx.push_str(&format!("선택 부서: {focus_dept}\n"));
    }
    if let Some(ref sched) = payload.schedule {
        prompt_ctx.push_str("\n[기존 보고서 주요 과업 요약]\n");
        for t in sched.upcoming_tasks.iter().take(15) {
            if !focus_title.is_empty() && !t.title.contains(&focus_title) && !focus_title.contains(&t.title) && t.importance_score < 70 {
                continue;
            }
            prompt_ctx.push_str(&format!(
                "- {} [{} / {} / 중요도 {}] {} | 요약: {}\n",
                t.due_raw, t.functional_dept, t.status, t.importance_score, t.title, t.summary_line
            ));
        }
    }
    prompt_ctx.push_str(&format!("\n사용자 추가 질의: {question}\n\n[새로 조회된 관련 원천 문서]\n"));
    for c in citations.iter().take(6) {
        prompt_ctx.push_str(&format!(
            "[{}] {} ({} · {}):\n{}\n\n",
            c.citation_no,
            c.asset_title,
            c.source_system,
            c.location_label,
            c.snippet.chars().take(1200).collect::<String>()
        ));
    }

    let mut ai_mode = "deterministic".to_string();
    let mut ai_model = "deterministic-sql-rust".to_string();
    let mut answer_summary = if citations.is_empty() {
        "추가 질의와 일치하는 원천 문서를 찾지 못했습니다. 과업명이나 부서 키워드를 구체화해 다시 질문해 주세요.".to_string()
    } else {
        format!(
            "관련 원천 문서 {}건을 바탕으로 '{}'에 대한 핵심 근거를 정리했습니다.",
            citations.len(),
            question
        )
    };
    let mut bullet_points: Vec<String> = citations
        .iter()
        .take(5)
        .map(|c| {
            let line = c
                .snippet
                .lines()
                .map(str::trim)
                .find(|l| l.chars().count() >= 10 && !l.starts_with('#') && !l.starts_with("---"))
                .unwrap_or(&c.asset_title);
            format!(
                "[{}] {} — {}",
                c.citation_no,
                c.asset_title,
                line.chars().take(140).collect::<String>()
            )
        })
        .collect();
    let mut action_recommendations: Vec<String> = Vec::new();

    if let Some(ref key) = gemini_key {
        let sys = "한국어 기업 전략·데이터 보고서 심층 분석가입니다. 기존 보고서 맥락과 새로 검색된 근거 문서 [1]~[6]만을 근거로 사용자의 추가 질의에 명확하고 실무적으로 답하세요. 절대 없는 날짜나 금액을 지어내지 말고 아래 JSON으로만 응답하세요:\n{\n  \"answer_summary\": \"질문에 대한 2~3문장 핵심 답변\",\n  \"bullet_points\": [\"근거 기반 세부 내용 1 [1]\", \"세부 내용 2 [2]\", \"세부 내용 3\"],\n  \"action_recommendations\": [\"즉시 실행/보고 권고안 1\", \"권고안 2\"]\n}";
        if let Ok((used_model, val)) = gemini_synthesize_dashboard_json(key, sys, &prompt_ctx).await {
            ai_mode = "gemini_hybrid".to_string();
            ai_model = used_model;
            if let Some(s) = val.get("answer_summary").and_then(|v| v.as_str()).map(str::trim) {
                if !s.is_empty() {
                    answer_summary = s.chars().take(800).collect();
                }
            }
            if let Some(arr) = val.get("bullet_points").and_then(|v| v.as_array()) {
                let pts: Vec<String> = arr
                    .iter()
                    .filter_map(|v| v.as_str().map(|s| s.trim().chars().take(240).collect::<String>()))
                    .filter(|s| !s.is_empty())
                    .take(8)
                    .collect();
                if !pts.is_empty() {
                    bullet_points = pts;
                }
            }
            if let Some(arr) = val.get("action_recommendations").and_then(|v| v.as_array()) {
                action_recommendations = arr
                    .iter()
                    .filter_map(|v| v.as_str().map(|s| s.trim().chars().take(220).collect::<String>()))
                    .filter(|s| !s.is_empty())
                    .take(5)
                    .collect();
            }
        }
    }

    let entry = ReportFollowupEntry {
        id: Uuid::new_v4().to_string(),
        created_at: chrono::Utc::now().to_rfc3339(),
        question: question.to_string(),
        focus_context: if !focus_title.is_empty() {
            focus_title
        } else {
            focus_dept
        },
        answer_summary,
        bullet_points,
        action_recommendations,
        citations,
        ai_mode: ai_mode.clone(),
        ai_model,
    };

    payload.followups.push(entry.clone());
    if payload.followups.len() > 30 {
        let excess = payload.followups.len() - 30;
        payload.followups.drain(0..excess);
    }
    let updated_json = serde_json::to_value(&payload).unwrap_or_else(|_| json!({}));
    if state
        .db
        .update_atlas_rag_run_result_json(viewer, run_uid, &updated_json)
        .await
        .is_err()
    {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "추가 질의 결과 저장 실패");
    }

    write_atlas_audit(
        &state,
        &ctx,
        &sess.user,
        "atlas.rag.followup",
        Some("atlas_rag_run"),
        Some(run.id),
        Some(&payload.title),
        "allow",
        Some(&json!({ "ai_mode": ai_mode, "citations": entry.citations.len() })),
        &format!("데이터 지도 보고서 내 추가 질의 실행: {}", question.chars().take(60).collect::<String>()),
    )
    .await;

    no_store_json(
        StatusCode::OK,
        json!({
            "followup": entry,
            "followups": payload.followups,
        }),
    )
}

#[derive(Deserialize)]
pub struct RagReviewLinkBody {
    pub review_doc_public_id: String,
    pub include_reference: Option<bool>,
}

pub async fn patch_atlas_rag_run_review_link(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Path(id_str): Path<String>,
    Json(body): Json<RagReviewLinkBody>,
) -> Response {
    let sess = match require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "PATCH /atlas/api/rag/runs/{id}/review-link",
        true,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    if !can_access_atlas(&sess.user) {
        return json_err(StatusCode::FORBIDDEN, "권한이 없습니다");
    }
    let (Ok(run_uid), Ok(rev_uid)) = (
        Uuid::parse_str(id_str.trim()),
        Uuid::parse_str(body.review_doc_public_id.trim()),
    ) else {
        return json_err(StatusCode::BAD_REQUEST, "올바르지 않은 UUID입니다");
    };
    let viewer = build_viewer(&sess, if body.include_reference.unwrap_or(false) { Some("1") } else { None });
    match state.db.set_atlas_rag_run_review_doc(viewer, run_uid, rev_uid).await {
        Ok(true) => no_store_json(StatusCode::OK, json!({ "ok": true })),
        Ok(false) => json_err(StatusCode::NOT_FOUND, "분석 이력을 찾을 수 없습니다"),
        Err(_) => json_err(StatusCode::INTERNAL_SERVER_ERROR, "연결 저장 실패"),
    }
}

const COMPANY_WORKBOARD_SCOPE: &str = "company:default";

async fn load_company_workboard_candidates(
    state: &AppState,
    viewer: AtlasViewer,
) -> Result<Vec<RagCandidateBlock>, String> {
    let company_viewer = AtlasViewer {
        include_reference: false,
        ..viewer
    };
    let db_cands = state
        .db
        .fetch_rag_candidate_blocks(
            company_viewer,
            "업무 마감일 결정 요청 할 일 진행 중 완료 기공료 AI PoC 계약이행 본기공소 인수인계",
            None,
            None,
            400,
        )
        .await
        .map_err(|_| "업무 보드 원천 데이터 조회 실패".to_string())?;
    Ok(db_cands
        .into_iter()
        .filter(|c| !c.is_reference_archive)
        .map(|c| RagCandidateBlock {
            block_id: c.block_id,
            asset_id: c.asset_id,
            asset_public_id: c.asset_public_id.to_string(),
            source_system: c.source_system,
            asset_title: c.asset_title,
            dept_code: c.dept_code,
            folder_trail: c.folder_trail,
            external_url: c.external_url,
            is_reference_archive: false,
            block_index: c.block_index,
            block_kind: c.block_kind,
            block_title: c.block_title,
            location_label: c.location_label,
            headers: json_str_array(&c.headers_json),
            rows: json_str_matrix(&c.rows_json),
            plain_text: c.plain_text,
            period_months: c.period_months,
            topic_tags: c.topic_tags,
            embedding: None,
        })
        .collect())
}

pub(crate) async fn refresh_company_workboard_internal(
    state: &AppState,
    sess: &moa_db::auth::SessionUser,
    force_ai: bool,
    anchor_override: Option<&str>,
) -> Result<(moa_db::atlas::AtlasWorkboardSnapshotRow, bool), String> {
    let viewer = build_viewer(sess, Some("0"));
    let (live_fp, asset_count) = state
        .db
        .compute_company_assets_fingerprint(viewer)
        .await
        .map_err(|_| "문서 지문 계산 실패".to_string())?;

    let existing = state
        .db
        .get_atlas_workboard_snapshot(COMPANY_WORKBOARD_SCOPE)
        .await
        .map_err(|_| "스냅샷 조회 실패".to_string())?;

    if let Some(ref snap) = existing {
        if !force_ai && snap.source_fingerprint == live_fp && anchor_override.is_none() {
            return Ok((snap.clone(), true));
        }
    }

    let anchor = anchor_override
        .map(str::trim)
        .filter(|s| s.len() == 10)
        .unwrap_or("2027-01-04");
    let cands = load_company_workboard_candidates(state, viewer).await?;
    let mut board = build_workboard_deterministic(&cands, anchor);

    let mut ai_mode = "deterministic".to_string();
    let mut ai_model = "deterministic-rust".to_string();

    let (gemini_key, _) = diagnose_atlas_gemini_status(state).await;
    if let Some(ref key) = gemini_key {
        let mut ctx_txt = format!(
            "기준일: {} | 예정 과업: {}건 | 단기 긴급: {}건 | 컨펌 대기: {}건\n\n[우선순위 후보]\n",
            board.anchor_date,
            board.schedule.upcoming_tasks.len(),
            board.schedule.first_week_count,
            board.schedule.pending_decisions.len()
        );
        for p in &board.priority_top3 {
            ctx_txt.push_str(&format!(
                "- {} [{}] {} (마감: {}) | 막힘: {} | 할 일: {}\n",
                p.rank, p.level, p.title, p.due, p.risk, p.action
            ));
        }
        ctx_txt.push_str("\n[주요 예정 과업 10건]\n");
        for t in board.schedule.upcoming_tasks.iter().take(10) {
            ctx_txt.push_str(&format!(
                "- {} [{}] {} ({}) | {}\n",
                t.due_raw, t.status, t.title, t.category, t.summary_line
            ));
        }
        for b in &board.briefings {
            ctx_txt.push_str(&format!("- 브리핑 [{}]: {} ({})\n", b.kicker, b.headline, b.subline));
        }

        let sys_wb = "한국어 기업 전략실 업무 보드 편집자입니다. 제공된 팩트(날짜·금액·과업명)만 사용해 짧고 직관적인 결론과 막힘 이유를 다듬으세요. 슬래시 날짜(1/5 등)와 AI 상투어(~배치했습니다, 한눈에, 확인할 수 있습니다)를 절대 쓰지 마세요. 반드시 아래 JSON으로만 응답:\n{\n  \"verdict_lines\": [\"가장 먼저 할 핵심 1줄 (28자 이내)\", \"이번 주 집중 마감 1줄 (28자 이내)\"],\n  \"priority_updates\": [{\"title\": \"기존 과업명\", \"risk\": \"놓치면 막히는 것 1줄\", \"action\": \"지금 바로 할 일 1줄\"}]\n}";
        if let Ok((used_model, llm_json)) =
            gemini_synthesize_dashboard_json(key, sys_wb, &ctx_txt).await
        {
            ai_mode = "gemini_hybrid".to_string();
            ai_model = used_model;
            apply_workboard_gemini_overlay(&mut board, &llm_json);
        }
    }

    let prev_count = existing.as_ref().map(|e| e.asset_count).unwrap_or(0);
    let changed_cnt = (asset_count as i32 - prev_count).abs().max(1);
    let board_json = serde_json::to_value(&board).unwrap_or_else(|_| json!({}));
    let saved = state
        .db
        .upsert_atlas_workboard_snapshot(
            COMPANY_WORKBOARD_SCOPE,
            &live_fp,
            anchor,
            &ai_mode,
            &ai_model,
            asset_count as i32,
            changed_cnt,
            &board_json,
        )
        .await
        .map_err(|_| "업무 보드 스냅샷 저장 실패".to_string())?;
    Ok((saved, false))
}

/// Zero-KRW read endpoint for the fixed Workboard tab. Never calls Gemini on GET.
pub async fn get_atlas_workboard(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let sess = match require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "GET /atlas/api/workboard",
        false,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    if !can_access_atlas(&sess.user) {
        return json_err(StatusCode::FORBIDDEN, "데이터 지도 권한이 없습니다");
    }

    let viewer = build_viewer(&sess, Some("0"));
    let (live_fp, live_count) = state
        .db
        .compute_company_assets_fingerprint(viewer)
        .await
        .unwrap_or_else(|_| (String::new(), 0));

    let snap = match state
        .db
        .get_atlas_workboard_snapshot(COMPANY_WORKBOARD_SCOPE)
        .await
    {
        Ok(Some(s)) => s,
        Ok(None) => {
            let cands = load_company_workboard_candidates(&state, viewer)
                .await
                .unwrap_or_default();
            let board = build_workboard_deterministic(&cands, "2027-01-04");
            let board_json = serde_json::to_value(&board).unwrap_or_else(|_| json!({}));
            match state
                .db
                .upsert_atlas_workboard_snapshot(
                    COMPANY_WORKBOARD_SCOPE,
                    &live_fp,
                    "2027-01-04",
                    "deterministic",
                    "deterministic-rust",
                    live_count as i32,
                    live_count as i32,
                    &board_json,
                )
                .await
            {
                Ok(saved) => saved,
                Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "초기 업무 보드 생성 실패"),
            }
        }
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "업무 보드 조회 실패"),
    };

    let checks_rows = state
        .db
        .list_atlas_workboard_checks(sess.user.id)
        .await
        .unwrap_or_default();
    let mut checks_map = serde_json::Map::new();
    for (k, v) in checks_rows {
        checks_map.insert(k, Value::Bool(v));
    }
    let stale = !live_fp.is_empty() && snap.source_fingerprint != live_fp;

    no_store_json(
        StatusCode::OK,
        json!({
            "snapshot": {
                "scope_key": snap.scope_key,
                "anchor_date": snap.anchor_date,
                "ai_mode": snap.ai_mode,
                "ai_model": snap.ai_model,
                "asset_count": snap.asset_count,
                "live_asset_count": live_count,
                "stale": stale,
                "synced_at": snap.synced_at,
                "updated_at": snap.updated_at,
            },
            "board": snap.board_json,
            "checks": Value::Object(checks_map),
        }),
    )
}

#[derive(Deserialize)]
pub struct WorkboardRefreshBody {
    pub force_ai: Option<bool>,
    pub anchor_date: Option<String>,
}

/// Refreshes the persisted Workboard snapshot. Calls Gemini Flash ONLY when company assets changed (or force_ai=true).
pub async fn post_atlas_workboard_refresh(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Json(body): Json<WorkboardRefreshBody>,
) -> Response {
    let sess = match require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "POST /atlas/api/workboard/refresh",
        true,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    if !can_access_atlas(&sess.user) {
        return json_err(StatusCode::FORBIDDEN, "데이터 지도 권한이 없습니다");
    }
    let force_ai = body.force_ai.unwrap_or(false);
    match refresh_company_workboard_internal(
        &state,
        &sess,
        force_ai,
        body.anchor_date.as_deref(),
    )
    .await
    {
        Ok((snap, skipped)) => {
            write_atlas_audit(
                &state,
                &ctx,
                &sess.user,
                "atlas.workboard.refresh",
                Some("atlas_workboard"),
                Some(snap.id),
                Some(&snap.scope_key),
                "allow",
                Some(&json!({ "ai_mode": snap.ai_mode, "skipped_unchanged": skipped, "force_ai": force_ai })),
                if skipped {
                    "업무 보드 변경분 없음 (AI 호출 생략 · 0원)"
                } else {
                    "업무 보드 스냅샷 갱신 완료"
                },
            )
            .await;

            let checks_rows = state
                .db
                .list_atlas_workboard_checks(sess.user.id)
                .await
                .unwrap_or_default();
            let mut checks_map = serde_json::Map::new();
            for (k, v) in checks_rows {
                checks_map.insert(k, Value::Bool(v));
            }
            no_store_json(
                StatusCode::OK,
                json!({
                    "ok": true,
                    "ai_skipped_unchanged": skipped,
                    "snapshot": {
                        "scope_key": snap.scope_key,
                        "anchor_date": snap.anchor_date,
                        "ai_mode": snap.ai_mode,
                        "ai_model": snap.ai_model,
                        "asset_count": snap.asset_count,
                        "live_asset_count": snap.asset_count,
                        "stale": false,
                        "synced_at": snap.synced_at,
                        "updated_at": snap.updated_at,
                    },
                    "board": snap.board_json,
                    "checks": Value::Object(checks_map),
                }),
            )
        }
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, &e),
    }
}

#[derive(Deserialize)]
pub struct WorkboardCheckBody {
    pub item_key: String,
    pub checked: bool,
}

pub async fn post_atlas_workboard_check(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Json(body): Json<WorkboardCheckBody>,
) -> Response {
    let sess = match require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "POST /atlas/api/workboard/checks",
        true,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    if !can_access_atlas(&sess.user) {
        return json_err(StatusCode::FORBIDDEN, "데이터 지도 권한이 없습니다");
    }
    let key = body.item_key.trim();
    if key.is_empty() || key.chars().count() > 160 {
        return json_err(StatusCode::BAD_REQUEST, "올바르지 않은 체크 항목 키입니다");
    }
    match state
        .db
        .set_atlas_workboard_check(sess.user.id, key, body.checked)
        .await
    {
        Ok(()) => no_store_json(StatusCode::OK, json!({ "ok": true, "item_key": key, "checked": body.checked })),
        Err(_) => json_err(StatusCode::INTERNAL_SERVER_ERROR, "체크 상태 저장 실패"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enforces_owner_only_toggle_exclusively_for_pkdkak1_non_acting() {
        assert!(can_toggle_reference_for("pkdkak1", false));
        assert!(!can_toggle_reference_for("pkdkak1", true));
        assert!(!can_toggle_reference_for("claude_admin01", false));
        assert!(!can_toggle_reference_for("employee01", false));
    }

    #[test]
    fn csv_escape_blocks_spreadsheet_formula_injection() {
        assert_eq!(csv_escape_cell("=cmd|' /C calc'!A0"), "'=cmd|' /C calc'!A0");
        assert_eq!(csv_escape_cell("+123"), "'+123");
        assert_eq!(csv_escape_cell("-123"), "'-123");
        assert_eq!(csv_escape_cell("@SUM(A1)"), "'@SUM(A1)");
        assert_eq!(csv_escape_cell("1,200,000"), "\"1,200,000\"");
    }
}

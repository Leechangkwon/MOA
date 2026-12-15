//! MOA SQL 워크벤치 · 병원 데이터 오케스트레이션 (`/sql/`) 페이지 및 API 핸들러.
//!
//! 실데이터(CSV·Excel·JSON·Sheets 붙여넣기)는 서버로 업로드하지 않고 브라우저 내 DuckDB-Wasm에서만 처리한다.
//! 서버 PostgreSQL(`tbox_re`)에는 SQL/LookML/시트 수식 자산, 버전 이력, KPI 용어 사전, 오케스트레이션 DAG 메타만 저장한다.

use std::collections::{HashMap, HashSet};

use axum::body::Body;
use axum::extract::{Extension, Path, Query, State};
use axum::http::header::{
    CACHE_CONTROL, CONTENT_DISPOSITION, CONTENT_LENGTH, CONTENT_SECURITY_POLICY, CONTENT_TYPE,
    RETRY_AFTER, X_CONTENT_TYPE_OPTIONS,
};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use moa_core::authz::{can_admin, can_community_write, can_read_item, LEVEL_PRIVATE, ROLE_GUEST};
use moa_core::security::csrf_token;
use moa_core::storage::storage_path_for;
use moa_core::RequestContext;
use moa_db::audit::AuditInput;
use moa_db::models::UserRow;
use moa_db::sql::{
    NewSqlAssetInput, NewSqlGlossaryInput, NewSqlPipelineInput, NewSqlPipelineRunInput,
    SqlAssetRow, SqlGlossaryRow, SqlPipelineRow, SqlPipelineRunRow, UpdateSqlAssetInput,
};
use moa_web::html::{escape_html, ASSET_VERSION};
use moa_web::shell::{render_module_shell, ModuleShellExtra, ShellModule, ShellOptions};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::files_handlers::{can_read_file_effective, load_user_perms};
use crate::middleware::{
    check_consent_gate, check_forced_gate, parse_design_prefs, redirect_found,
    require_gated_api_session, resolve_session_with_ip, sidebar_collapsed_from_headers,
};
use crate::router::{no_store_html, to_page_user, AppState};

/// 1단계: 브라우저 로컬 DuckDB-Wasm 실행을 위해 `'wasm-unsafe-eval'`과 `worker-src 'self' blob:`만 허용하고,
/// `connect-src 'self' blob: data:`로 외부 인터넷 전송을 브라우저 CSP 수준에서 원천 차단한다.
const SQL_WORKBENCH_CSP: &str = "default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; worker-src 'self' blob:; style-src 'self'; img-src 'self' data: blob:; font-src 'self' data:; connect-src 'self' blob: data:; manifest-src 'self'; object-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'";
/// Phase 2 opt-in (`MOA_SQL_GCP_ENABLED=1` 또는 `MOA_GCP_OAUTH_CLIENT_ID` 설정 시): 브라우저에서 Google OAuth · BigQuery · Sheets API로만 직접 읽기 전용 연결 허용 (MOA 서버 경유 없음).
const SQL_WORKBENCH_CSP_GCP: &str = "default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; worker-src 'self' blob:; style-src 'self'; img-src 'self' data: blob:; font-src 'self' data:; connect-src 'self' blob: data: https://bigquery.googleapis.com https://sheets.googleapis.com https://oauth2.googleapis.com; manifest-src 'self'; object-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'";
const SQL_GCP_CALLBACK_CSP: &str = "default-src 'none'; script-src 'self'; style-src 'self'; object-src 'none'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

pub fn is_valid_gcp_client_id(raw: &str) -> bool {
    let s = raw.trim();
    !s.is_empty()
        && s.len() <= 160
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
        && s.ends_with(".apps.googleusercontent.com")
}

pub fn gcp_oauth_config_from_env() -> (bool, String) {
    let flag = std::env::var("MOA_SQL_GCP_ENABLED")
        .map(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
        .unwrap_or(false);
    let client_id = std::env::var("MOA_GCP_OAUTH_CLIENT_ID")
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| is_valid_gcp_client_id(v))
        .unwrap_or_default();
    (flag || !client_id.is_empty(), client_id)
}

const MAX_SQL_BODY_CHARS: usize = 200_000;
const MAX_TBOX_DATA_BYTES: usize = 50 * 1024 * 1024;
const ALLOWED_DIALECTS: &[&str] = &[
    "bigquery",
    "duckdb",
    "postgresql",
    "mysql",
    "lookml",
    "sheets_formula",
    "dataform_sqlx",
];
const ALLOWED_CATEGORIES: &[&str] = &[
    "general",
    "revenue",
    "emr",
    "appointment",
    "marketing",
    "cohort",
    "looker",
    "staging",
    "mart",
    "report",
    "dq",
];
const ALLOWED_GLOSSARY_DOMAINS: &[&str] = &[
    "hospital",
    "revenue",
    "emr",
    "marketing",
    "cohort",
    "looker",
    "general",
];
const ALLOWED_VISIBILITIES: &[&str] = &["private", "team", "company"];
const ALLOWED_DATA_EXTS: &[&str] = &["csv", "tsv", "xlsx", "json", "ndjson", "parquet", "txt"];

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

pub fn is_valid_dialect(v: &str) -> bool {
    ALLOWED_DIALECTS.contains(&v)
}

pub fn is_valid_category(v: &str) -> bool {
    ALLOWED_CATEGORIES.contains(&v)
}

pub fn is_valid_glossary_domain(v: &str) -> bool {
    ALLOWED_GLOSSARY_DOMAINS.contains(&v)
}

pub fn is_valid_visibility(v: &str) -> bool {
    ALLOWED_VISIBILITIES.contains(&v)
}

pub fn is_valid_run_status(v: &str) -> bool {
    matches!(v, "ok" | "warn" | "fail")
}

pub fn is_allowed_data_ext(ext: &str) -> bool {
    let norm = ext.trim().trim_start_matches('.').to_ascii_lowercase();
    ALLOWED_DATA_EXTS.contains(&norm.as_str())
}

fn can_access_sql_app(user: &UserRow) -> bool {
    user.role != ROLE_GUEST && can_community_write(&user.role)
}

fn can_read_scoped(
    user: &UserRow,
    created_by: i64,
    visibility: &str,
    team_id: Option<i64>,
    archived: bool,
) -> bool {
    if archived || !can_access_sql_app(user) {
        return false;
    }
    if can_admin(&user.role) || created_by == user.id {
        return true;
    }
    match visibility {
        "company" => true,
        "team" => user.team_id.is_some() && team_id == user.team_id,
        _ => false,
    }
}

fn can_manage_scoped(user: &UserRow, created_by: i64, archived: bool) -> bool {
    if archived || !can_access_sql_app(user) {
        return false;
    }
    created_by == user.id || can_admin(&user.role)
}

fn clean_tags(raw: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for item in raw {
        let s = item.trim();
        if s.is_empty() || s.chars().count() > 32 {
            continue;
        }
        if !out.iter().any(|x: &String| x.eq_ignore_ascii_case(s)) {
            out.push(s.to_string());
        }
        if out.len() >= 12 {
            break;
        }
    }
    out
}

pub fn extract_template_params(body: &str) -> Vec<String> {
    let mut out = Vec::new();
    let bytes = body.as_bytes();
    let mut i = 0usize;
    while i + 3 < bytes.len() {
        if bytes[i] == b'{' && bytes[i + 1] == b'{' {
            let start = i + 2;
            let mut end = start;
            while end + 1 < bytes.len() && !(bytes[end] == b'}' && bytes[end + 1] == b'}') {
                end += 1;
            }
            if end + 1 < bytes.len() && bytes[end] == b'}' && bytes[end + 1] == b'}' {
                let raw = body[start..end].trim();
                if !raw.is_empty()
                    && raw.len() <= 48
                    && raw
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
                    && !out.iter().any(|p| p == raw)
                {
                    out.push(raw.to_string());
                }
                i = end + 2;
                continue;
            }
        }
        i += 1;
    }
    out
}

/// DAG JSON의 노드 ID·의존성 순환(Cycle) 여부를 검증한다.
pub fn validate_dag_json(dag: &Value) -> Result<(), &'static str> {
    let Some(obj) = dag.as_object() else {
        return Err("dag_json은 JSON 객체여야 합니다");
    };
    let nodes = obj
        .get("nodes")
        .and_then(|v| v.as_array())
        .ok_or("dag_json.nodes 배열이 필요합니다")?;
    if nodes.len() > 80 {
        return Err("파이프라인 노드는 최대 80개까지 허용됩니다");
    }
    let mut node_ids: HashSet<String> = HashSet::new();
    for node in nodes {
        let id = node
            .get("id")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .unwrap_or("");
        if id.is_empty()
            || id.len() > 64
            || !id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        {
            return Err("노드 id는 1~64자 영문/숫자/_/- 조합이어야 합니다");
        }
        if !node_ids.insert(id.to_string()) {
            return Err("중복된 노드 id가 있습니다");
        }
        let layer = node
            .get("layer")
            .and_then(|v| v.as_str())
            .unwrap_or("staging");
        if !matches!(layer, "source" | "staging" | "mart" | "report") {
            return Err("노드 layer는 source · staging · mart · report 중 하나여야 합니다");
        }
    }

    let mut adj: HashMap<String, Vec<String>> = HashMap::new();
    let mut indeg: HashMap<String, usize> = node_ids.iter().map(|k| (k.clone(), 0)).collect();
    if let Some(edges) = obj.get("edges").and_then(|v| v.as_array()) {
        if edges.len() > 300 {
            return Err("파이프라인 연결선은 최대 300개까지 허용됩니다");
        }
        for edge in edges {
            let from = edge
                .get("from")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .unwrap_or("");
            let to = edge
                .get("to")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .unwrap_or("");
            if !node_ids.contains(from) || !node_ids.contains(to) || from == to {
                return Err("연결선(edges)의 from/to 노드가 올바르지 않습니다");
            }
            adj.entry(from.to_string()).or_default().push(to.to_string());
            *indeg.entry(to.to_string()).or_insert(0) += 1;
        }
    }

    // Kahn's topological sort to reject cycles
    let mut queue: Vec<String> = indeg
        .iter()
        .filter(|(_, &deg)| deg == 0)
        .map(|(k, _)| k.clone())
        .collect();
    let mut visited = 0usize;
    while let Some(u) = queue.pop() {
        visited += 1;
        if let Some(nexts) = adj.get(&u) {
            for v in nexts {
                if let Some(d) = indeg.get_mut(v) {
                    *d -= 1;
                    if *d == 0 {
                        queue.push(v.clone());
                    }
                }
            }
        }
    }
    if visited != node_ids.len() {
        return Err("파이프라인 DAG에 순환 의존성(Cycle)이 있습니다");
    }
    Ok(())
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
        return Err("팀 공개로 설정하려면 대상 팀을 선택해야 합니다");
    };
    if !can_admin(&user.role) && user.team_id != Some(tid) {
        return Err("본인 소속 팀으로만 팀 공개할 수 있습니다");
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

async fn write_sql_audit(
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

fn sha256_bytes_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex::encode(hasher.finalize())
}

pub async fn sql_root_redirect() -> Response {
    redirect_found("/sql/")
}

pub async fn sql_index_page(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let Some(sess) = resolve_session_with_ip(&state, &headers, ctx.client_ip.as_deref()).await
    else {
        return redirect_found("/tbox/login?to=/sql/");
    };
    if let Some(blocked) = check_forced_gate(&state, &ctx, &sess, "GET /sql/", true, false).await {
        return blocked;
    }
    if let Some(blocked) =
        check_consent_gate(&state, &ctx, &sess, "GET /sql/", true, Some("/sql/")).await
    {
        return blocked;
    }
    if !can_access_sql_app(&sess.user) {
        return no_store_html(
            StatusCode::FORBIDDEN,
            "<!DOCTYPE html><html lang=\"ko\"><body><p>SQL 워크벤치에 접근할 권한이 없습니다.</p><p><a href=\"/\">모아 홈으로</a></p></body></html>".to_string(),
        );
    }

    let csrf = csrf_token(&sess.session_id, &state.config.app_secret);
    let prefs = parse_design_prefs(&headers, sess.user.high_contrast);
    let sidebar_collapsed = sidebar_collapsed_from_headers(&headers);
    let team_name = match sess.user.team_id {
        Some(tid) if sess.acting => state.db.get_team_name(tid).await.ok().flatten(),
        _ => None,
    };
    let opts = ShellOptions {
        title: "SQL 워크벤치 · 병원 데이터 오케스트레이션",
        active_nav: "sql-workbench",
        page_key: "sql-workbench",
        msg_top: false,
        help_key: Some("sql"),
        alerts_pwa: false,
        acting: sess.acting,
        real_role: &sess.real_role,
        acting_team_name: team_name.as_deref(),
        sidebar_collapsed,
    };
    let vendor_dir = state.config.public_assets_dir.join("sql/vendor");
    let duckdb_ready = vendor_dir.join("duckdb-mvp.wasm").is_file()
        && vendor_dir.join("duckdb-browser-mvp.worker.js").is_file();
    let xlsx_ready = vendor_dir.join("xlsx.bundle.js").is_file();
    let extra = ModuleShellExtra {
        module: ShellModule::Sql,
        cafe_area: false,
        palette_ver: None,
        page_css: &["sql.css"],
        extra_defer_scripts: &["sql-engine.js", "sql-hospital-pack.js", "sql-dental-pack.js", "sql.js"],
        page_kind: None,
        sidebar_projects: &[],
        sidebar_projects_more: false,
    };

    let body = format!(
        r##"<section id="sql-workbench-app" class="sql-app" data-csrf="{csrf}" data-user-id="{uid}" data-user-role="{role}" data-duckdb-ready="{duckdb_ready}" data-xlsx-ready="{xlsx_ready}" aria-live="polite">
  <p class="help">SQL 워크벤치를 불러오는 중입니다…</p>
</section>"##,
        csrf = escape_html(&csrf),
        uid = sess.user.id,
        role = escape_html(&sess.user.role),
        duckdb_ready = if duckdb_ready { "1" } else { "0" },
        xlsx_ready = if xlsx_ready { "1" } else { "0" },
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
    let (gcp_enabled, _) = gcp_oauth_config_from_env();
    let csp = if gcp_enabled {
        SQL_WORKBENCH_CSP_GCP
    } else {
        SQL_WORKBENCH_CSP
    };
    let mut res = no_store_html(StatusCode::OK, html);
    res.headers_mut().insert(
        CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(csp),
    );
    res
}

/// Phase 2 브라우저 전용 Google OAuth 콜백(해시 프래그먼트의 읽기 전용 액세스 토큰을 부모 `/sql/` 창으로 전달 후 닫음).
pub async fn sql_gcp_oauth_callback_page(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let Some(sess) = resolve_session_with_ip(&state, &headers, ctx.client_ip.as_deref()).await
    else {
        return redirect_found("/tbox/login?to=/sql/");
    };
    if let Some(blocked) =
        check_forced_gate(&state, &ctx, &sess, "GET /sql/gcp-callback", true, false).await
    {
        return blocked;
    }
    if let Some(blocked) = check_consent_gate(
        &state,
        &ctx,
        &sess,
        "GET /sql/gcp-callback",
        true,
        Some("/sql/"),
    )
    .await
    {
        return blocked;
    }
    if !can_access_sql_app(&sess.user) {
        return no_store_html(
            StatusCode::FORBIDDEN,
            "<!DOCTYPE html><html lang=\"ko\"><body><p>권한이 없습니다.</p></body></html>"
                .to_string(),
        );
    }

    let html = format!(
        r##"<!DOCTYPE html>
<html lang="ko">
<head>
<meta charset="utf-8">
<title>MOA SQL · Google 인증 콜백</title>
<link rel="stylesheet" href="/tbox/assets/sql.css?v={ver}">
</head>
<body>
<main class="sql-panel">
  <h1 class="sql-panel__title">Google OAuth 연결 처리</h1>
  <p id="sql-gcp-cb-msg" class="help">Google 인증 응답을 SQL 워크벤치로 전달하는 중입니다…</p>
</main>
<script defer src="/tbox/assets/sql-gcp-callback.js?v={ver}"></script>
</body>
</html>"##,
        ver = escape_html(ASSET_VERSION),
    );
    let mut res = no_store_html(StatusCode::OK, html);
    res.headers_mut().insert(
        CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(SQL_GCP_CALLBACK_CSP),
    );
    res
}

pub async fn get_sql_bootstrap(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let sess =
        match require_gated_api_session(&state, &ctx, &headers, "GET /sql/api/bootstrap", false)
            .await
        {
            Ok(s) => s,
            Err(res) => return res,
        };
    if !can_access_sql_app(&sess.user) {
        return json_err(StatusCode::FORBIDDEN, "SQL 워크벤치 권한이 없습니다");
    }
    let is_admin = can_admin(&sess.user.role);
    let assets = match state
        .db
        .list_sql_assets(sess.user.id, is_admin, sess.user.team_id)
        .await
    {
        Ok(v) => v,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "SQL 목록을 불러오지 못했습니다"),
    };
    let glossaries = state
        .db
        .list_sql_glossaries(sess.user.id, is_admin, sess.user.team_id)
        .await
        .unwrap_or_default();
    let pipelines = state
        .db
        .list_sql_pipelines(sess.user.id, is_admin, sess.user.team_id)
        .await
        .unwrap_or_default();
    let teams = state.db.list_active_teams().await.unwrap_or_default();
    let vendor_dir = state.config.public_assets_dir.join("sql/vendor");
    let (gcp_enabled, gcp_client_id) = gcp_oauth_config_from_env();

    no_store_json(
        StatusCode::OK,
        json!({
            "user": {
                "id": sess.user.id,
                "username": sess.user.username,
                "display_name": sess.user.display_name,
                "role": sess.user.role,
                "team_id": sess.user.team_id,
                "is_admin": is_admin,
            },
            "teams": teams,
            "assets": assets,
            "glossaries": glossaries,
            "pipelines": pipelines,
            "dialects": ALLOWED_DIALECTS,
            "categories": ALLOWED_CATEGORIES,
            "glossary_domains": ALLOWED_GLOSSARY_DOMAINS,
            "vendor_ready": {
                "duckdb": vendor_dir.join("duckdb-mvp.wasm").is_file(),
                "xlsx": vendor_dir.join("xlsx.bundle.js").is_file(),
            },
            "gcp": {
                "enabled": gcp_enabled,
                "client_id": gcp_client_id,
                "redirect_uri_path": "/sql/gcp-callback",
            }
        }),
    )
}

#[derive(Deserialize)]
pub struct AssetMutationBody {
    pub title: Option<String>,
    pub description: Option<String>,
    pub dialect: Option<String>,
    pub category: Option<String>,
    pub body: Option<String>,
    pub params_json: Option<Value>,
    pub tags: Option<Vec<String>>,
    pub visibility: Option<String>,
    pub team_id: Option<i64>,
    pub is_starred: Option<bool>,
    pub change_summary: Option<String>,
}

pub async fn get_sql_assets(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let sess =
        match require_gated_api_session(&state, &ctx, &headers, "GET /sql/api/assets", false).await
        {
            Ok(s) => s,
            Err(res) => return res,
        };
    if !can_access_sql_app(&sess.user) {
        return json_err(StatusCode::FORBIDDEN, "권한이 없습니다");
    }
    match state
        .db
        .list_sql_assets(sess.user.id, can_admin(&sess.user.role), sess.user.team_id)
        .await
    {
        Ok(assets) => no_store_json(StatusCode::OK, json!({ "assets": assets })),
        Err(_) => json_err(StatusCode::INTERNAL_SERVER_ERROR, "SQL 목록 조회 실패"),
    }
}

pub async fn post_sql_asset(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Json(input): Json<AssetMutationBody>,
) -> Response {
    let sess =
        match require_gated_api_session(&state, &ctx, &headers, "POST /sql/api/assets", true).await
        {
            Ok(s) => s,
            Err(res) => return res,
        };
    if !can_access_sql_app(&sess.user) {
        return json_err(StatusCode::FORBIDDEN, "SQL 자산을 만들 권한이 없습니다");
    }

    let title = input.title.as_deref().unwrap_or("").trim();
    if title.is_empty() || title.chars().count() > 200 {
        return json_err(StatusCode::BAD_REQUEST, "제목은 1~200자여야 합니다");
    }
    let description = input.description.as_deref().unwrap_or("").trim();
    if description.chars().count() > 2000 {
        return json_err(StatusCode::BAD_REQUEST, "설명은 2000자 이하여야 합니다");
    }
    let dialect = input.dialect.as_deref().unwrap_or("bigquery").trim();
    if !is_valid_dialect(dialect) {
        return json_err(StatusCode::BAD_REQUEST, "지원하지 않는 SQL/쿼리 형식입니다");
    }
    let category = input.category.as_deref().unwrap_or("general").trim();
    if !is_valid_category(category) {
        return json_err(StatusCode::BAD_REQUEST, "지원하지 않는 카테고리입니다");
    }
    let body_text = input.body.as_deref().unwrap_or("");
    if body_text.chars().count() > MAX_SQL_BODY_CHARS {
        return json_err(StatusCode::BAD_REQUEST, "SQL 본문은 200,000자 이하여야 합니다");
    }
    let params_val = input.params_json.unwrap_or_else(|| json!([]));
    if !params_val.is_array() || params_val.to_string().len() > 32768 {
        return json_err(StatusCode::BAD_REQUEST, "파라미터 정의 형식이 올바르지 않습니다");
    }
    let tags_vec = clean_tags(input.tags.as_deref().unwrap_or(&[]));
    let tags_val = json!(tags_vec);
    let (visibility, team_id) = match resolve_team_scope(
        &state,
        &sess.user,
        input.visibility.as_deref().unwrap_or("private"),
        input.team_id,
    )
    .await
    {
        Ok(v) => v,
        Err(msg) => return json_err(StatusCode::BAD_REQUEST, msg),
    };
    let change_summary = input
        .change_summary
        .as_deref()
        .unwrap_or("최초 생성")
        .trim()
        .chars()
        .take(1000)
        .collect::<String>();

    let created = match state
        .db
        .create_sql_asset(&NewSqlAssetInput {
            title,
            description,
            dialect,
            category,
            body: body_text,
            params_json: &params_val,
            tags: &tags_val,
            visibility: &visibility,
            team_id,
            is_starred: input.is_starred.unwrap_or(false),
            change_summary: &change_summary,
            actor_id: sess.user.id,
        })
        .await
    {
        Ok(a) => a,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "SQL 자산 저장에 실패했습니다"),
    };

    write_sql_audit(
        &state,
        &ctx,
        &sess.user,
        "sql.asset.create",
        Some("sql_asset"),
        Some(created.id),
        Some(&created.title),
        "allow",
        Some(&json!({ "dialect": created.dialect, "category": created.category, "visibility": created.visibility })),
        &format!("SQL 자산 생성: {}", created.title),
    )
    .await;

    no_store_json(StatusCode::CREATED, json!({ "asset": created }))
}

pub async fn get_sql_asset_detail(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Path(id_str): Path<String>,
) -> Response {
    let sess =
        match require_gated_api_session(&state, &ctx, &headers, "GET /sql/api/assets/{id}", false)
            .await
        {
            Ok(s) => s,
            Err(res) => return res,
        };
    let Ok(public_id) = Uuid::parse_str(id_str.trim()) else {
        return json_err(StatusCode::BAD_REQUEST, "올바르지 않은 자산 ID입니다");
    };
    let Some(asset) = state.db.find_sql_asset_by_public_id(public_id).await.ok().flatten() else {
        return json_err(StatusCode::NOT_FOUND, "SQL 자산을 찾을 수 없습니다");
    };
    if !can_read_asset(&sess.user, &asset) {
        return json_err(StatusCode::FORBIDDEN, "열람 권한이 없습니다");
    }
    let versions = state
        .db
        .list_sql_asset_versions(asset.id)
        .await
        .unwrap_or_default();
    let detected_params = extract_template_params(&asset.body);
    no_store_json(
        StatusCode::OK,
        json!({
            "asset": asset,
            "versions": versions,
            "detected_params": detected_params,
            "can_manage": can_manage_scoped(&sess.user, asset.created_by, asset.archived_at.is_some()),
        }),
    )
}

fn can_read_asset(user: &UserRow, asset: &SqlAssetRow) -> bool {
    can_read_scoped(
        user,
        asset.created_by,
        &asset.visibility,
        asset.team_id,
        asset.archived_at.is_some(),
    )
}

pub async fn patch_sql_asset(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Path(id_str): Path<String>,
    Json(input): Json<AssetMutationBody>,
) -> Response {
    let sess =
        match require_gated_api_session(&state, &ctx, &headers, "PATCH /sql/api/assets/{id}", true)
            .await
        {
            Ok(s) => s,
            Err(res) => return res,
        };
    let Ok(public_id) = Uuid::parse_str(id_str.trim()) else {
        return json_err(StatusCode::BAD_REQUEST, "올바르지 않은 자산 ID입니다");
    };
    let Some(existing) = state.db.find_sql_asset_by_public_id(public_id).await.ok().flatten() else {
        return json_err(StatusCode::NOT_FOUND, "SQL 자산을 찾을 수 없습니다");
    };
    if !can_manage_scoped(&sess.user, existing.created_by, existing.archived_at.is_some()) {
        return json_err(StatusCode::FORBIDDEN, "이 SQL 자산을 수정할 권한이 없습니다");
    }

    let title = input
        .title
        .as_deref()
        .map(str::trim)
        .unwrap_or(existing.title.as_str());
    if title.is_empty() || title.chars().count() > 200 {
        return json_err(StatusCode::BAD_REQUEST, "제목은 1~200자여야 합니다");
    }
    let description = input
        .description
        .as_deref()
        .map(str::trim)
        .unwrap_or(existing.description.as_str());
    if description.chars().count() > 2000 {
        return json_err(StatusCode::BAD_REQUEST, "설명은 2000자 이하여야 합니다");
    }
    let dialect = input
        .dialect
        .as_deref()
        .map(str::trim)
        .unwrap_or(existing.dialect.as_str());
    if !is_valid_dialect(dialect) {
        return json_err(StatusCode::BAD_REQUEST, "지원하지 않는 SQL/쿼리 형식입니다");
    }
    let category = input
        .category
        .as_deref()
        .map(str::trim)
        .unwrap_or(existing.category.as_str());
    if !is_valid_category(category) {
        return json_err(StatusCode::BAD_REQUEST, "지원하지 않는 카테고리입니다");
    }
    let body_text = input.body.as_deref().unwrap_or(existing.body.as_str());
    if body_text.chars().count() > MAX_SQL_BODY_CHARS {
        return json_err(StatusCode::BAD_REQUEST, "SQL 본문은 200,000자 이하여야 합니다");
    }
    let params_val = input.params_json.unwrap_or_else(|| existing.params_json.clone());
    if !params_val.is_array() || params_val.to_string().len() > 32768 {
        return json_err(StatusCode::BAD_REQUEST, "파라미터 정의 형식이 올바르지 않습니다");
    }
    let tags_val = match input.tags.as_deref() {
        Some(raw) => json!(clean_tags(raw)),
        None => existing.tags.clone(),
    };
    let (visibility, team_id) = match resolve_team_scope(
        &state,
        &sess.user,
        input
            .visibility
            .as_deref()
            .unwrap_or(existing.visibility.as_str()),
        input.team_id.or(existing.team_id),
    )
    .await
    {
        Ok(v) => v,
        Err(msg) => return json_err(StatusCode::BAD_REQUEST, msg),
    };
    let is_starred = input.is_starred.unwrap_or(existing.is_starred);
    let bump_version = body_text != existing.body
        || dialect != existing.dialect
        || params_val != existing.params_json;
    let change_summary = input
        .change_summary
        .as_deref()
        .unwrap_or("본문 수정")
        .trim()
        .chars()
        .take(1000)
        .collect::<String>();

    let updated = match state
        .db
        .update_sql_asset(
            existing.id,
            existing.public_id,
            &UpdateSqlAssetInput {
                title,
                description,
                dialect,
                category,
                body: body_text,
                params_json: &params_val,
                tags: &tags_val,
                visibility: &visibility,
                team_id,
                is_starred,
                bump_version,
                change_summary: &change_summary,
                actor_id: sess.user.id,
            },
        )
        .await
    {
        Ok(a) => a,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "SQL 자산 수정에 실패했습니다"),
    };

    write_sql_audit(
        &state,
        &ctx,
        &sess.user,
        "sql.asset.update",
        Some("sql_asset"),
        Some(updated.id),
        Some(&updated.title),
        "allow",
        Some(&json!({ "version": updated.current_version, "bump": bump_version })),
        &format!("SQL 자산 수정: {} (v{})", updated.title, updated.current_version),
    )
    .await;

    no_store_json(StatusCode::OK, json!({ "asset": updated }))
}

pub async fn delete_sql_asset(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Path(id_str): Path<String>,
) -> Response {
    let sess = match require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "DELETE /sql/api/assets/{id}",
        true,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    let Ok(public_id) = Uuid::parse_str(id_str.trim()) else {
        return json_err(StatusCode::BAD_REQUEST, "올바르지 않은 자산 ID입니다");
    };
    let Some(existing) = state.db.find_sql_asset_by_public_id(public_id).await.ok().flatten() else {
        return json_err(StatusCode::NOT_FOUND, "SQL 자산을 찾을 수 없습니다");
    };
    if !can_manage_scoped(&sess.user, existing.created_by, existing.archived_at.is_some()) {
        return json_err(StatusCode::FORBIDDEN, "삭제 권한이 없습니다");
    }
    match state.db.archive_sql_asset(existing.id, sess.user.id).await {
        Ok(true) => {
            write_sql_audit(
                &state,
                &ctx,
                &sess.user,
                "sql.asset.archive",
                Some("sql_asset"),
                Some(existing.id),
                Some(&existing.title),
                "allow",
                None,
                &format!("SQL 자산 보관: {}", existing.title),
            )
            .await;
            no_store_json(StatusCode::OK, json!({ "ok": true }))
        }
        _ => json_err(StatusCode::INTERNAL_SERVER_ERROR, "보관 처리에 실패했습니다"),
    }
}

pub async fn get_sql_asset_versions(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Path(id_str): Path<String>,
) -> Response {
    let sess = match require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "GET /sql/api/assets/{id}/versions",
        false,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    let Ok(public_id) = Uuid::parse_str(id_str.trim()) else {
        return json_err(StatusCode::BAD_REQUEST, "올바르지 않은 자산 ID입니다");
    };
    let Some(asset) = state.db.find_sql_asset_by_public_id(public_id).await.ok().flatten() else {
        return json_err(StatusCode::NOT_FOUND, "SQL 자산을 찾을 수 없습니다");
    };
    if !can_read_asset(&sess.user, &asset) {
        return json_err(StatusCode::FORBIDDEN, "열람 권한이 없습니다");
    }
    match state.db.list_sql_asset_versions(asset.id).await {
        Ok(versions) => no_store_json(StatusCode::OK, json!({ "versions": versions })),
        Err(_) => json_err(StatusCode::INTERNAL_SERVER_ERROR, "버전 이력 조회 실패"),
    }
}

pub async fn post_sql_asset_restore(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Path((id_str, ver_no)): Path<(String, i32)>,
) -> Response {
    let sess = match require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "POST /sql/api/assets/{id}/restore/{ver}",
        true,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    let Ok(public_id) = Uuid::parse_str(id_str.trim()) else {
        return json_err(StatusCode::BAD_REQUEST, "올바르지 않은 자산 ID입니다");
    };
    let Some(existing) = state.db.find_sql_asset_by_public_id(public_id).await.ok().flatten() else {
        return json_err(StatusCode::NOT_FOUND, "SQL 자산을 찾을 수 없습니다");
    };
    if !can_manage_scoped(&sess.user, existing.created_by, existing.archived_at.is_some()) {
        return json_err(StatusCode::FORBIDDEN, "복원 권한이 없습니다");
    }
    let Some(target) = state
        .db
        .find_sql_asset_version(existing.id, ver_no)
        .await
        .ok()
        .flatten()
    else {
        return json_err(StatusCode::NOT_FOUND, "해당 버전을 찾을 수 없습니다");
    };
    let summary = format!("v{} 버전으로 복원", target.version_no);
    match state
        .db
        .update_sql_asset(
            existing.id,
            existing.public_id,
            &UpdateSqlAssetInput {
                title: &existing.title,
                description: &existing.description,
                dialect: &target.dialect,
                category: &existing.category,
                body: &target.body,
                params_json: &target.params_json,
                tags: &existing.tags,
                visibility: &existing.visibility,
                team_id: existing.team_id,
                is_starred: existing.is_starred,
                bump_version: true,
                change_summary: &summary,
                actor_id: sess.user.id,
            },
        )
        .await
    {
        Ok(updated) => {
            write_sql_audit(
                &state,
                &ctx,
                &sess.user,
                "sql.asset.restore",
                Some("sql_asset"),
                Some(updated.id),
                Some(&updated.title),
                "allow",
                Some(&json!({ "restored_from": target.version_no, "new_version": updated.current_version })),
                &format!("SQL 자산 복원: {} (v{} -> v{})", updated.title, target.version_no, updated.current_version),
            )
            .await;
            no_store_json(StatusCode::OK, json!({ "asset": updated }))
        }
        Err(_) => json_err(StatusCode::INTERNAL_SERVER_ERROR, "버전 복원에 실패했습니다"),
    }
}

#[derive(Deserialize)]
pub struct GlossaryMutationBody {
    pub term: Option<String>,
    pub code: Option<String>,
    pub domain: Option<String>,
    pub definition: Option<String>,
    pub formula_sql: Option<String>,
    pub owner_note: Option<String>,
    pub visibility: Option<String>,
    pub team_id: Option<i64>,
}

fn can_read_glossary(user: &UserRow, g: &SqlGlossaryRow) -> bool {
    can_read_scoped(
        user,
        g.created_by,
        &g.visibility,
        g.team_id,
        g.archived_at.is_some(),
    )
}

pub async fn get_sql_glossaries(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let sess = match require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "GET /sql/api/glossaries",
        false,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    if !can_access_sql_app(&sess.user) {
        return json_err(StatusCode::FORBIDDEN, "권한이 없습니다");
    }
    match state
        .db
        .list_sql_glossaries(sess.user.id, can_admin(&sess.user.role), sess.user.team_id)
        .await
    {
        Ok(glossaries) => no_store_json(StatusCode::OK, json!({ "glossaries": glossaries })),
        Err(_) => json_err(StatusCode::INTERNAL_SERVER_ERROR, "KPI 사전 조회 실패"),
    }
}

pub async fn post_sql_glossary(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Json(input): Json<GlossaryMutationBody>,
) -> Response {
    let sess = match require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "POST /sql/api/glossaries",
        true,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    if !can_access_sql_app(&sess.user) {
        return json_err(StatusCode::FORBIDDEN, "권한이 없습니다");
    }
    let term = input.term.as_deref().unwrap_or("").trim();
    if term.is_empty() || term.chars().count() > 120 {
        return json_err(StatusCode::BAD_REQUEST, "지표/용어 이름은 1~120자여야 합니다");
    }
    let code = input.code.as_deref().unwrap_or("").trim();
    if code.chars().count() > 80 {
        return json_err(StatusCode::BAD_REQUEST, "코드는 80자 이하여야 합니다");
    }
    let domain = input.domain.as_deref().unwrap_or("hospital").trim();
    if !is_valid_glossary_domain(domain) {
        return json_err(StatusCode::BAD_REQUEST, "올바르지 않은 도메인입니다");
    }
    let definition = input.definition.as_deref().unwrap_or("").trim();
    if definition.chars().count() > 4000 {
        return json_err(StatusCode::BAD_REQUEST, "정의는 4000자 이하여야 합니다");
    }
    let formula_sql = input.formula_sql.as_deref().unwrap_or("");
    if formula_sql.chars().count() > 20000 {
        return json_err(StatusCode::BAD_REQUEST, "계산식 SQL은 20,000자 이하여야 합니다");
    }
    let owner_note = input.owner_note.as_deref().unwrap_or("").trim();
    if owner_note.chars().count() > 1000 {
        return json_err(StatusCode::BAD_REQUEST, "비고는 1000자 이하여야 합니다");
    }
    let (visibility, team_id) = match resolve_team_scope(
        &state,
        &sess.user,
        input.visibility.as_deref().unwrap_or("private"),
        input.team_id,
    )
    .await
    {
        Ok(v) => v,
        Err(msg) => return json_err(StatusCode::BAD_REQUEST, msg),
    };
    match state
        .db
        .create_sql_glossary(&NewSqlGlossaryInput {
            term,
            code,
            domain,
            definition,
            formula_sql,
            owner_note,
            visibility: &visibility,
            team_id,
            actor_id: sess.user.id,
        })
        .await
    {
        Ok(g) => {
            write_sql_audit(
                &state,
                &ctx,
                &sess.user,
                "sql.glossary.create",
                Some("sql_glossary"),
                Some(g.id),
                Some(&g.term),
                "allow",
                None,
                &format!("KPI/용어 등록: {}", g.term),
            )
            .await;
            no_store_json(StatusCode::CREATED, json!({ "glossary": g }))
        }
        Err(_) => json_err(StatusCode::INTERNAL_SERVER_ERROR, "KPI 등록 실패"),
    }
}

pub async fn patch_sql_glossary(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Path(id_str): Path<String>,
    Json(input): Json<GlossaryMutationBody>,
) -> Response {
    let sess = match require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "PATCH /sql/api/glossaries/{id}",
        true,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    let Ok(public_id) = Uuid::parse_str(id_str.trim()) else {
        return json_err(StatusCode::BAD_REQUEST, "올바르지 않은 ID입니다");
    };
    let Some(existing) = state
        .db
        .find_sql_glossary_by_public_id(public_id)
        .await
        .ok()
        .flatten()
    else {
        return json_err(StatusCode::NOT_FOUND, "KPI 항목을 찾을 수 없습니다");
    };
    if !can_read_glossary(&sess.user, &existing)
        || !can_manage_scoped(&sess.user, existing.created_by, existing.archived_at.is_some())
    {
        return json_err(StatusCode::FORBIDDEN, "수정 권한이 없습니다");
    }
    let term = input
        .term
        .as_deref()
        .map(str::trim)
        .unwrap_or(existing.term.as_str());
    if term.is_empty() || term.chars().count() > 120 {
        return json_err(StatusCode::BAD_REQUEST, "지표/용어 이름은 1~120자여야 합니다");
    }
    let code = input
        .code
        .as_deref()
        .map(str::trim)
        .unwrap_or(existing.code.as_str());
    if code.chars().count() > 80 {
        return json_err(StatusCode::BAD_REQUEST, "코드는 80자 이하여야 합니다");
    }
    let domain = input
        .domain
        .as_deref()
        .map(str::trim)
        .unwrap_or(existing.domain.as_str());
    if !is_valid_glossary_domain(domain) {
        return json_err(StatusCode::BAD_REQUEST, "올바르지 않은 도메인입니다");
    }
    let definition = input
        .definition
        .as_deref()
        .map(str::trim)
        .unwrap_or(existing.definition.as_str());
    if definition.chars().count() > 4000 {
        return json_err(StatusCode::BAD_REQUEST, "정의는 4000자 이하여야 합니다");
    }
    let formula_sql = input
        .formula_sql
        .as_deref()
        .unwrap_or(existing.formula_sql.as_str());
    if formula_sql.chars().count() > 20000 {
        return json_err(StatusCode::BAD_REQUEST, "계산식 SQL은 20,000자 이하여야 합니다");
    }
    let owner_note = input
        .owner_note
        .as_deref()
        .map(str::trim)
        .unwrap_or(existing.owner_note.as_str());
    if owner_note.chars().count() > 1000 {
        return json_err(StatusCode::BAD_REQUEST, "비고는 1000자 이하여야 합니다");
    }
    let (visibility, team_id) = match resolve_team_scope(
        &state,
        &sess.user,
        input
            .visibility
            .as_deref()
            .unwrap_or(existing.visibility.as_str()),
        input.team_id.or(existing.team_id),
    )
    .await
    {
        Ok(v) => v,
        Err(msg) => return json_err(StatusCode::BAD_REQUEST, msg),
    };
    match state
        .db
        .update_sql_glossary(
            existing.id,
            existing.public_id,
            &NewSqlGlossaryInput {
                term,
                code,
                domain,
                definition,
                formula_sql,
                owner_note,
                visibility: &visibility,
                team_id,
                actor_id: sess.user.id,
            },
        )
        .await
    {
        Ok(g) => {
            write_sql_audit(
                &state,
                &ctx,
                &sess.user,
                "sql.glossary.update",
                Some("sql_glossary"),
                Some(g.id),
                Some(&g.term),
                "allow",
                Some(&json!({ "domain": g.domain, "visibility": g.visibility })),
                &format!("KPI/용어 수정: {}", g.term),
            )
            .await;
            no_store_json(StatusCode::OK, json!({ "glossary": g }))
        }
        Err(_) => json_err(StatusCode::INTERNAL_SERVER_ERROR, "KPI 수정 실패"),
    }
}

pub async fn delete_sql_glossary(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Path(id_str): Path<String>,
) -> Response {
    let sess = match require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "DELETE /sql/api/glossaries/{id}",
        true,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    let Ok(public_id) = Uuid::parse_str(id_str.trim()) else {
        return json_err(StatusCode::BAD_REQUEST, "올바르지 않은 ID입니다");
    };
    let Some(existing) = state
        .db
        .find_sql_glossary_by_public_id(public_id)
        .await
        .ok()
        .flatten()
    else {
        return json_err(StatusCode::NOT_FOUND, "KPI 항목을 찾을 수 없습니다");
    };
    if !can_manage_scoped(&sess.user, existing.created_by, existing.archived_at.is_some()) {
        return json_err(StatusCode::FORBIDDEN, "삭제 권한이 없습니다");
    }
    match state.db.archive_sql_glossary(existing.id, sess.user.id).await {
        Ok(true) => {
            write_sql_audit(
                &state,
                &ctx,
                &sess.user,
                "sql.glossary.archive",
                Some("sql_glossary"),
                Some(existing.id),
                Some(&existing.term),
                "allow",
                None,
                &format!("KPI/용어 보관: {}", existing.term),
            )
            .await;
            no_store_json(StatusCode::OK, json!({ "ok": true }))
        }
        _ => json_err(StatusCode::INTERNAL_SERVER_ERROR, "삭제 실패"),
    }
}

#[derive(Deserialize)]
pub struct PipelineMutationBody {
    pub title: Option<String>,
    pub description: Option<String>,
    pub visibility: Option<String>,
    pub team_id: Option<i64>,
    pub dag_json: Option<Value>,
}

fn can_read_pipeline(user: &UserRow, p: &SqlPipelineRow) -> bool {
    can_read_scoped(
        user,
        p.created_by,
        &p.visibility,
        p.team_id,
        p.archived_at.is_some(),
    )
}

pub async fn get_sql_pipelines(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let sess =
        match require_gated_api_session(&state, &ctx, &headers, "GET /sql/api/pipelines", false)
            .await
        {
            Ok(s) => s,
            Err(res) => return res,
        };
    if !can_access_sql_app(&sess.user) {
        return json_err(StatusCode::FORBIDDEN, "권한이 없습니다");
    }
    match state
        .db
        .list_sql_pipelines(sess.user.id, can_admin(&sess.user.role), sess.user.team_id)
        .await
    {
        Ok(pipelines) => no_store_json(StatusCode::OK, json!({ "pipelines": pipelines })),
        Err(_) => json_err(StatusCode::INTERNAL_SERVER_ERROR, "파이프라인 조회 실패"),
    }
}

pub async fn post_sql_pipeline(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Json(input): Json<PipelineMutationBody>,
) -> Response {
    let sess =
        match require_gated_api_session(&state, &ctx, &headers, "POST /sql/api/pipelines", true)
            .await
        {
            Ok(s) => s,
            Err(res) => return res,
        };
    if !can_access_sql_app(&sess.user) {
        return json_err(StatusCode::FORBIDDEN, "권한이 없습니다");
    }
    let title = input.title.as_deref().unwrap_or("").trim();
    if title.is_empty() || title.chars().count() > 200 {
        return json_err(StatusCode::BAD_REQUEST, "파이프라인 제목은 1~200자여야 합니다");
    }
    let description = input.description.as_deref().unwrap_or("").trim();
    if description.chars().count() > 2000 {
        return json_err(StatusCode::BAD_REQUEST, "설명은 2000자 이하여야 합니다");
    }
    let dag_json = input
        .dag_json
        .unwrap_or_else(|| json!({ "nodes": [], "edges": [], "params": [] }));
    if dag_json.to_string().len() > 262144 {
        return json_err(StatusCode::BAD_REQUEST, "DAG 크기는 256KiB 이하여야 합니다");
    }
    if let Err(msg) = validate_dag_json(&dag_json) {
        return json_err(StatusCode::BAD_REQUEST, msg);
    }
    let (visibility, team_id) = match resolve_team_scope(
        &state,
        &sess.user,
        input.visibility.as_deref().unwrap_or("private"),
        input.team_id,
    )
    .await
    {
        Ok(v) => v,
        Err(msg) => return json_err(StatusCode::BAD_REQUEST, msg),
    };
    match state
        .db
        .create_sql_pipeline(&NewSqlPipelineInput {
            title,
            description,
            visibility: &visibility,
            team_id,
            dag_json: &dag_json,
            actor_id: sess.user.id,
        })
        .await
    {
        Ok(p) => {
            write_sql_audit(
                &state,
                &ctx,
                &sess.user,
                "sql.pipeline.create",
                Some("sql_pipeline"),
                Some(p.id),
                Some(&p.title),
                "allow",
                None,
                &format!("SQL 파이프라인 생성: {}", p.title),
            )
            .await;
            no_store_json(StatusCode::CREATED, json!({ "pipeline": p }))
        }
        Err(_) => json_err(StatusCode::INTERNAL_SERVER_ERROR, "파이프라인 저장 실패"),
    }
}

pub async fn patch_sql_pipeline(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Path(id_str): Path<String>,
    Json(input): Json<PipelineMutationBody>,
) -> Response {
    let sess = match require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "PATCH /sql/api/pipelines/{id}",
        true,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    let Ok(public_id) = Uuid::parse_str(id_str.trim()) else {
        return json_err(StatusCode::BAD_REQUEST, "올바르지 않은 ID입니다");
    };
    let Some(existing) = state
        .db
        .find_sql_pipeline_by_public_id(public_id)
        .await
        .ok()
        .flatten()
    else {
        return json_err(StatusCode::NOT_FOUND, "파이프라인을 찾을 수 없습니다");
    };
    if !can_read_pipeline(&sess.user, &existing)
        || !can_manage_scoped(&sess.user, existing.created_by, existing.archived_at.is_some())
    {
        return json_err(StatusCode::FORBIDDEN, "수정 권한이 없습니다");
    }
    let title = input
        .title
        .as_deref()
        .map(str::trim)
        .unwrap_or(existing.title.as_str());
    if title.is_empty() || title.chars().count() > 200 {
        return json_err(StatusCode::BAD_REQUEST, "제목은 1~200자여야 합니다");
    }
    let description = input
        .description
        .as_deref()
        .map(str::trim)
        .unwrap_or(existing.description.as_str());
    if description.chars().count() > 2000 {
        return json_err(StatusCode::BAD_REQUEST, "설명은 2000자 이하여야 합니다");
    }
    let dag_json = input.dag_json.unwrap_or_else(|| existing.dag_json.clone());
    if dag_json.to_string().len() > 262144 {
        return json_err(StatusCode::BAD_REQUEST, "DAG 크기는 256KiB 이하여야 합니다");
    }
    if let Err(msg) = validate_dag_json(&dag_json) {
        return json_err(StatusCode::BAD_REQUEST, msg);
    }
    let (visibility, team_id) = match resolve_team_scope(
        &state,
        &sess.user,
        input
            .visibility
            .as_deref()
            .unwrap_or(existing.visibility.as_str()),
        input.team_id.or(existing.team_id),
    )
    .await
    {
        Ok(v) => v,
        Err(msg) => return json_err(StatusCode::BAD_REQUEST, msg),
    };
    match state
        .db
        .update_sql_pipeline(
            existing.id,
            existing.public_id,
            &NewSqlPipelineInput {
                title,
                description,
                visibility: &visibility,
                team_id,
                dag_json: &dag_json,
                actor_id: sess.user.id,
            },
        )
        .await
    {
        Ok(p) => {
            write_sql_audit(
                &state,
                &ctx,
                &sess.user,
                "sql.pipeline.update",
                Some("sql_pipeline"),
                Some(p.id),
                Some(&p.title),
                "allow",
                Some(&json!({ "visibility": p.visibility })),
                &format!("SQL 파이프라인 수정: {}", p.title),
            )
            .await;
            no_store_json(StatusCode::OK, json!({ "pipeline": p }))
        }
        Err(_) => json_err(StatusCode::INTERNAL_SERVER_ERROR, "파이프라인 수정 실패"),
    }
}

pub async fn delete_sql_pipeline(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Path(id_str): Path<String>,
) -> Response {
    let sess = match require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "DELETE /sql/api/pipelines/{id}",
        true,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    let Ok(public_id) = Uuid::parse_str(id_str.trim()) else {
        return json_err(StatusCode::BAD_REQUEST, "올바르지 않은 ID입니다");
    };
    let Some(existing) = state
        .db
        .find_sql_pipeline_by_public_id(public_id)
        .await
        .ok()
        .flatten()
    else {
        return json_err(StatusCode::NOT_FOUND, "파이프라인을 찾을 수 없습니다");
    };
    if !can_manage_scoped(&sess.user, existing.created_by, existing.archived_at.is_some()) {
        return json_err(StatusCode::FORBIDDEN, "삭제 권한이 없습니다");
    }
    match state.db.archive_sql_pipeline(existing.id, sess.user.id).await {
        Ok(true) => {
            write_sql_audit(
                &state,
                &ctx,
                &sess.user,
                "sql.pipeline.archive",
                Some("sql_pipeline"),
                Some(existing.id),
                Some(&existing.title),
                "allow",
                None,
                &format!("SQL 파이프라인 보관: {}", existing.title),
            )
            .await;
            no_store_json(StatusCode::OK, json!({ "ok": true }))
        }
        _ => json_err(StatusCode::INTERNAL_SERVER_ERROR, "삭제 실패"),
    }
}

#[derive(Deserialize)]
pub struct PipelineRunCreateBody {
    pub pipeline_public_id: Option<String>,
    pub pipeline_key: Option<String>,
    pub pipeline_title: Option<String>,
    pub report_month: Option<String>,
    pub status: Option<String>,
    pub node_count: Option<i32>,
    pub dq_passed: Option<i32>,
    pub dq_warned: Option<i32>,
    pub dq_failed: Option<i32>,
    pub had_unmasked_phi: Option<bool>,
    pub sources_json: Option<Value>,
    pub summary_json: Option<Value>,
    pub review_doc_public_id: Option<String>,
    pub visibility: Option<String>,
    pub team_id: Option<i64>,
}

pub async fn get_sql_pipeline_runs(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let sess = match require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "GET /sql/api/pipeline-runs",
        false,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    if !can_access_sql_app(&sess.user) {
        return json_err(StatusCode::FORBIDDEN, "권한이 없습니다");
    }
    match state
        .db
        .list_sql_pipeline_runs(sess.user.id, can_admin(&sess.user.role), sess.user.team_id, 50)
        .await
    {
        Ok(runs) => {
            let items: Vec<Value> = runs
                .into_iter()
                .map(|r: SqlPipelineRunRow| {
                    json!({
                        "public_id": r.public_id,
                        "pipeline_key": r.pipeline_key,
                        "pipeline_title": r.pipeline_title,
                        "report_month": r.report_month,
                        "status": r.status,
                        "node_count": r.node_count,
                        "dq_passed": r.dq_passed,
                        "dq_warned": r.dq_warned,
                        "dq_failed": r.dq_failed,
                        "had_unmasked_phi": r.had_unmasked_phi,
                        "sources_json": r.sources_json,
                        "summary_json": r.summary_json,
                        "review_doc_public_id": r.review_doc_public_id,
                        "visibility": r.visibility,
                        "team_name": r.team_name,
                        "executor_name": r.executor_display_name.unwrap_or(r.executor_username),
                        "executed_at": r.executed_at,
                    })
                })
                .collect();
            no_store_json(StatusCode::OK, json!({ "runs": items }))
        }
        Err(_) => json_err(StatusCode::INTERNAL_SERVER_ERROR, "실행 이력 조회 오류"),
    }
}

pub async fn post_sql_pipeline_run(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Json(input): Json<PipelineRunCreateBody>,
) -> Response {
    let sess = match require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "POST /sql/api/pipeline-runs",
        true,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    if !can_access_sql_app(&sess.user) {
        return json_err(StatusCode::FORBIDDEN, "권한이 없습니다");
    }
    let pipeline_title = input.pipeline_title.as_deref().unwrap_or("").trim();
    if pipeline_title.is_empty() || pipeline_title.chars().count() > 200 {
        return json_err(StatusCode::BAD_REQUEST, "파이프라인 제목은 1~200자여야 합니다");
    }
    let pipeline_key = input.pipeline_key.as_deref().unwrap_or("").trim();
    if pipeline_key.chars().count() > 120 {
        return json_err(StatusCode::BAD_REQUEST, "파이프라인 키는 120자 이하여야 합니다");
    }
    let report_month = input.report_month.as_deref().unwrap_or("").trim();
    if report_month.chars().count() > 20 {
        return json_err(StatusCode::BAD_REQUEST, "기준월 형식이 올바르지 않습니다");
    }
    let status = input.status.as_deref().unwrap_or("ok").trim();
    if !is_valid_run_status(status) {
        return json_err(StatusCode::BAD_REQUEST, "실행 상태는 ok, warn, fail 중 하나여야 합니다");
    }
    let node_count = input.node_count.unwrap_or(0);
    if !(0..=200).contains(&node_count) {
        return json_err(StatusCode::BAD_REQUEST, "노드 수 범위가 올바르지 않습니다");
    }
    let dq_passed = input.dq_passed.unwrap_or(0).max(0);
    let dq_warned = input.dq_warned.unwrap_or(0).max(0);
    let dq_failed = input.dq_failed.unwrap_or(0).max(0);
    let had_unmasked_phi = input.had_unmasked_phi.unwrap_or(false);

    let sources_json = input.sources_json.unwrap_or_else(|| json!([]));
    if !sources_json.is_array() || sources_json.to_string().len() > 16384 {
        return json_err(StatusCode::BAD_REQUEST, "sources_json 형식 또는 크기 오류");
    }
    let summary_json = input.summary_json.unwrap_or_else(|| json!({}));
    if !summary_json.is_object() || summary_json.to_string().len() > 16384 {
        return json_err(StatusCode::BAD_REQUEST, "summary_json 형식 또는 크기 오류");
    }

    let review_doc_public_id = match input
        .review_doc_public_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(raw) => match Uuid::parse_str(raw) {
            Ok(u) => Some(u),
            Err(_) => return json_err(StatusCode::BAD_REQUEST, "review_doc_public_id 형식 오류"),
        },
        None => None,
    };

    let pipeline_id = match input
        .pipeline_public_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(raw) => {
            let Ok(pid) = Uuid::parse_str(raw) else {
                return json_err(StatusCode::BAD_REQUEST, "pipeline_public_id 형식 오류");
            };
            match state.db.find_sql_pipeline_by_public_id(pid).await {
                Ok(Some(p))
                    if can_read_scoped(
                        &sess.user,
                        p.created_by,
                        &p.visibility,
                        p.team_id,
                        p.archived_at.is_some(),
                    ) =>
                {
                    Some(p.id)
                }
                _ => None,
            }
        }
        None => None,
    };

    let (visibility, team_id) = match resolve_team_scope(
        &state,
        &sess.user,
        input.visibility.as_deref().unwrap_or("private"),
        input.team_id,
    )
    .await
    {
        Ok(v) => v,
        Err(msg) => return json_err(StatusCode::BAD_REQUEST, msg),
    };

    match state
        .db
        .insert_sql_pipeline_run(&NewSqlPipelineRunInput {
            pipeline_id,
            pipeline_key,
            pipeline_title,
            report_month,
            status,
            node_count,
            dq_passed,
            dq_warned,
            dq_failed,
            had_unmasked_phi,
            sources_json: &sources_json,
            summary_json: &summary_json,
            review_doc_public_id,
            visibility: &visibility,
            team_id,
            executed_by: sess.user.id,
        })
        .await
    {
        Ok(r) => {
            write_sql_audit(
                &state,
                &ctx,
                &sess.user,
                "sql.pipeline.run",
                Some("sql_pipeline_run"),
                Some(r.id),
                Some(&r.pipeline_title),
                "allow",
                Some(&json!({
                    "report_month": r.report_month,
                    "status": r.status,
                    "dq_passed": r.dq_passed,
                    "dq_failed": r.dq_failed,
                    "had_unmasked_phi": r.had_unmasked_phi,
                })),
                &format!("SQL 파이프라인 실행 이력 기록: {} ({})", r.pipeline_title, r.report_month),
            )
            .await;
            no_store_json(
                StatusCode::CREATED,
                json!({
                    "run": {
                        "public_id": r.public_id,
                        "pipeline_key": r.pipeline_key,
                        "pipeline_title": r.pipeline_title,
                        "report_month": r.report_month,
                        "status": r.status,
                        "node_count": r.node_count,
                        "dq_passed": r.dq_passed,
                        "dq_warned": r.dq_warned,
                        "dq_failed": r.dq_failed,
                        "had_unmasked_phi": r.had_unmasked_phi,
                        "sources_json": r.sources_json,
                        "summary_json": r.summary_json,
                        "review_doc_public_id": r.review_doc_public_id,
                        "visibility": r.visibility,
                        "team_name": r.team_name,
                        "executor_name": r.executor_display_name.unwrap_or(r.executor_username),
                        "executed_at": r.executed_at,
                    }
                }),
            )
        }
        Err(_) => json_err(StatusCode::INTERNAL_SERVER_ERROR, "실행 이력 저장 실패"),
    }
}

#[derive(Deserialize)]
pub struct TboxFilesQuery {
    pub q: Option<String>,
}

pub fn is_tbox_file_sql_eligible(
    scan_status: &str,
    exec_content: bool,
    ext: &str,
    size_bytes: i64,
) -> bool {
    scan_status == "clean"
        && !exec_content
        && is_allowed_data_ext(ext)
        && size_bytes >= 0
        && (size_bytes as usize) <= MAX_TBOX_DATA_BYTES
}

/// 자료실(`/tbox/`)에서 SQL 워크벤치로 불러올 수 있는 클린 데이터 파일 목록을 반환한다.
pub async fn list_tbox_files_for_sql(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Query(params): Query<TboxFilesQuery>,
) -> Response {
    let sess = match require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "GET /sql/api/tbox-files",
        false,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    if !can_access_sql_app(&sess.user) {
        return json_err(StatusCode::FORBIDDEN, "권한이 없습니다");
    }
    let Ok(perms) = load_user_perms(&state, &sess.user.role).await else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    };
    let q_trimmed: Option<String> = params
        .q
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.chars().take(100).collect());

    let Ok(rows) = state
        .db
        .list_active_files(None, q_trimmed.as_deref(), "created_at", "desc")
        .await
    else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "자료실 목록 조회 오류");
    };
    let priv_file_ids: HashSet<i64> = state
        .db
        .visible_private_file_ids(sess.user.id)
        .await
        .unwrap_or_default()
        .into_iter()
        .collect();

    let eligible: Vec<Value> = rows
        .into_iter()
        .filter(|f| {
            is_tbox_file_sql_eligible(&f.scan_status, f.exec_content, &f.ext, f.size_bytes)
                && ((f.access_level == LEVEL_PRIVATE && priv_file_ids.contains(&f.id))
                    || (f.access_level != LEVEL_PRIVATE
                        && can_read_item(
                            &sess.user.role,
                            sess.user.id,
                            sess.user.team_id,
                            &perms,
                            &f.access_level,
                            f.team_id,
                            f.uploaded_by,
                        )))
        })
        .take(100)
        .map(|f| {
            json!({
                "id": f.public_id,
                "name": f.original_name,
                "ext": f.ext,
                "size_bytes": f.size_bytes,
                "folder_name": f.folder_name,
                "access_level": f.access_level,
                "created_at": f.created_at,
            })
        })
        .collect();

    let total = eligible.len();
    no_store_json(
        StatusCode::OK,
        json!({
            "items": eligible,
            "total": total,
        }),
    )
}

/// 자료실(`/tbox/`)의 읽기 가능한 데이터 파일(CSV·TSV·XLSX·JSON·Parquet)을 브라우저 DuckDB-Wasm로 안전하게 전달한다.
pub async fn get_tbox_file_for_sql(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Path(id_str): Path<String>,
) -> Response {
    let sess = match require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "GET /sql/api/tbox-files/{id}/raw",
        false,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    if !can_access_sql_app(&sess.user) {
        return json_err(StatusCode::FORBIDDEN, "권한이 없습니다");
    }
    let Ok(file_uuid) = Uuid::parse_str(id_str.trim()) else {
        return json_err(StatusCode::BAD_REQUEST, "올바르지 않은 file_id입니다");
    };
    let Ok(perms) = load_user_perms(&state, &sess.user.role).await else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    };
    let Ok(Some(file)) = state.db.find_file_by_public_id(file_uuid, false).await else {
        return json_err(StatusCode::NOT_FOUND, "자료실 파일을 찾을 수 없습니다");
    };
    if !can_read_file_effective(&state, &sess.user, &perms, &file)
        .await
        .0
    {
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
        return json_err(
            StatusCode::FORBIDDEN,
            "실행 요소가 포함되었거나 격리된 파일은 불러올 수 없습니다",
        );
    }
    if !is_allowed_data_ext(&file.ext) {
        return json_err(
            StatusCode::BAD_REQUEST,
            "CSV·TSV·XLSX·JSON·NDJSON·Parquet·TXT 형식만 SQL 워크벤치로 불러올 수 있습니다",
        );
    }
    if file.size_bytes as usize > MAX_TBOX_DATA_BYTES {
        return json_err(
            StatusCode::PAYLOAD_TOO_LARGE,
            "워크벤치 직접 불러오기는 50MB 이하 파일만 지원합니다",
        );
    }
    let Ok(path) = storage_path_for(&state.config.storage_dir, &file.stored_name) else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "저장 경로 오류");
    };
    let Ok(bytes) = tokio::fs::read(&path).await else {
        return json_err(StatusCode::NOT_FOUND, "원본 파일 데이터를 읽을 수 없습니다");
    };
    if sha256_bytes_hex(&bytes) != file.sha256 {
        return json_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "원본 파일 무결성 확인에 실패했습니다",
        );
    }

    write_sql_audit(
        &state,
        &ctx,
        &sess.user,
        "sql.tbox.import",
        Some("file"),
        Some(file.id),
        Some(&file.original_name),
        "allow",
        Some(&json!({ "ext": file.ext, "size_bytes": file.size_bytes })),
        &format!("SQL 워크벤치 자료실 파일 로드: {}", file.original_name),
    )
    .await;

    let clean_name: String = file
        .original_name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let len_str = bytes.len().to_string();
    let mut res = Response::builder()
        .status(StatusCode::OK)
        .header(CONTENT_TYPE, "application/octet-stream")
        .header(CONTENT_LENGTH, len_str)
        .header(CACHE_CONTROL, "no-store")
        .header(X_CONTENT_TYPE_OPTIONS, "nosniff")
        .header(
            CONTENT_DISPOSITION,
            format!("attachment; filename=\"{clean_name}\""),
        )
        .body(Body::from(bytes))
        .unwrap_or_else(|_| json_err(StatusCode::INTERNAL_SERVER_ERROR, "응답 생성 오류"));
    res.headers_mut().insert(
        "X-Moa-Original-Name",
        HeaderValue::from_str(&clean_name).unwrap_or_else(|_| HeaderValue::from_static("data.csv")),
    );
    res
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn validates_dialects_categories_and_data_extensions() {
        assert!(is_valid_dialect("bigquery"));
        assert!(is_valid_dialect("lookml"));
        assert!(is_valid_dialect("sheets_formula"));
        assert!(is_valid_dialect("dataform_sqlx"));
        assert!(!is_valid_dialect("oracle"));

        assert!(is_valid_category("revenue"));
        assert!(is_valid_category("emr"));
        assert!(is_valid_category("dq"));
        assert!(!is_valid_category("unknown"));

        assert!(is_allowed_data_ext("csv"));
        assert!(is_allowed_data_ext(".XLSX"));
        assert!(is_allowed_data_ext("parquet"));
        assert!(!is_allowed_data_ext("exe"));
        assert!(!is_allowed_data_ext("html"));
    }

    #[test]
    fn extracts_unique_template_parameters_cleanly() {
        let sql = "SELECT * FROM raw_visits WHERE visit_date BETWEEN '{{start_date}}' AND '{{ end_date }}' AND branch = '{{branch}}' AND dept != '{{start_date}}' AND bad = '{{a;DROP}}'";
        let params = extract_template_params(sql);
        assert_eq!(params, vec!["start_date", "end_date", "branch"]);
    }

    #[test]
    fn dag_validator_accepts_valid_4_layer_pipeline_and_rejects_cycles() {
        let valid = json!({
            "nodes": [
                { "id": "src_billing", "layer": "source" },
                { "id": "stg_billing", "layer": "staging" },
                { "id": "mart_rev", "layer": "mart" },
                { "id": "rep_daily", "layer": "report" }
            ],
            "edges": [
                { "from": "src_billing", "to": "stg_billing" },
                { "from": "stg_billing", "to": "mart_rev" },
                { "from": "mart_rev", "to": "rep_daily" }
            ]
        });
        assert!(validate_dag_json(&valid).is_ok());

        let cyclic = json!({
            "nodes": [
                { "id": "a", "layer": "staging" },
                { "id": "b", "layer": "mart" }
            ],
            "edges": [
                { "from": "a", "to": "b" },
                { "from": "b", "to": "a" }
            ]
        });
        assert!(validate_dag_json(&cyclic).is_err());
    }

    #[test]
    fn validates_tbox_file_sql_eligibility() {
        assert!(is_tbox_file_sql_eligible("clean", false, "xlsx", 1024));
        assert!(is_tbox_file_sql_eligible("clean", false, "CSV", 0));
        assert!(!is_tbox_file_sql_eligible("pending", false, "csv", 1024));
        assert!(!is_tbox_file_sql_eligible("infected", false, "csv", 1024));
        assert!(!is_tbox_file_sql_eligible("clean", true, "csv", 1024));
        assert!(!is_tbox_file_sql_eligible("clean", false, "html", 1024));
        assert!(!is_tbox_file_sql_eligible("clean", false, "csv", -1));
        assert!(!is_tbox_file_sql_eligible(
            "clean",
            false,
            "csv",
            (MAX_TBOX_DATA_BYTES + 1) as i64
        ));
    }

    #[test]
    fn validates_pipeline_run_statuses() {
        assert!(is_valid_run_status("ok"));
        assert!(is_valid_run_status("warn"));
        assert!(is_valid_run_status("fail"));
        assert!(!is_valid_run_status("error"));
        assert!(!is_valid_run_status(""));
    }

    #[test]
    fn validates_gcp_csp_and_client_id() {
        assert!(is_valid_gcp_client_id(
            "123456789012-abc123def.apps.googleusercontent.com"
        ));
        assert!(!is_valid_gcp_client_id(""));
        assert!(!is_valid_gcp_client_id("bad-client-id.example.com"));
        assert!(!is_valid_gcp_client_id(
            "123456<script>.apps.googleusercontent.com"
        ));
        assert!(SQL_WORKBENCH_CSP.contains("connect-src 'self' blob: data:;"));
        assert!(!SQL_WORKBENCH_CSP.contains("googleapis.com"));
        assert!(SQL_WORKBENCH_CSP_GCP.contains("https://bigquery.googleapis.com"));
        assert!(SQL_WORKBENCH_CSP_GCP.contains("https://sheets.googleapis.com"));
        assert!(SQL_WORKBENCH_CSP_GCP.contains("https://oauth2.googleapis.com"));
        assert!(SQL_WORKBENCH_CSP_GCP.contains("script-src 'self' 'wasm-unsafe-eval';"));
        assert!(SQL_GCP_CALLBACK_CSP.contains("script-src 'self';"));
    }
}

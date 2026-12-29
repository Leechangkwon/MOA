#![forbid(unsafe_code)]

use std::net::SocketAddr;
use std::process::{Command, Stdio};
use std::time::Duration;

use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use base64::Engine;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue, AUTHORIZATION, CONTENT_TYPE, USER_AGENT};
use reqwest::redirect::Policy;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::atlas_crypto::sign_rs256_jwt;
use crate::atlas_profiler::{
    classify_topics, extract_bigquery_sql_sources, extract_google_workspace_urls,
    extract_looker_studio_urls, extract_period_months, period_bounds, profile_2d_table,
    ProfiledColumn,
};
use crate::fetch_guard::{parse_target, resolve_public_ip};
use crate::sensitive::scan_text_sensitive;

pub const ATLAS_USER_AGENT: &str = "moa-atlas/1";
pub const DEFAULT_MAX_BQ_SCAN_BYTES: i64 = 1_073_741_824; // 1 GiB
const MAX_RESPONSE_BYTES: usize = 16 * 1024 * 1024;

pub const ATLAS_ALLOWED_HOSTS: &[&str] = &[
    "api.notion.com",
    "oauth2.googleapis.com",
    "www.googleapis.com",
    "sheets.googleapis.com",
    "slides.googleapis.com",
    "docs.googleapis.com",
    "bigquery.googleapis.com",
];

pub const GOOGLE_READONLY_SCOPES: &[&str] = &[
    "https://www.googleapis.com/auth/drive.readonly",
    "https://www.googleapis.com/auth/spreadsheets.readonly",
    "https://www.googleapis.com/auth/presentations.readonly",
    "https://www.googleapis.com/auth/documents.readonly",
    "https://www.googleapis.com/auth/bigquery.readonly",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CollectedBlock {
    pub block_index: i32,
    pub block_kind: String,
    pub block_title: String,
    pub location_label: String,
    pub headers_json: Value,
    pub rows_json: Value,
    pub plain_text: String,
    pub period_months: Vec<String>,
    pub topic_tags: Vec<String>,
    pub row_count: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CollectedAsset {
    pub source_system: String,
    pub external_id: String,
    pub external_url: String,
    pub folder_trail: String,
    pub title: String,
    pub summary: String,
    pub doc_genre: String,
    pub work_status: String,
    pub period_min: String,
    pub period_max: String,
    pub covered_months: Vec<String>,
    pub topic_tags: Vec<String>,
    pub sheet_or_tab_names: Vec<String>,
    pub columns: Vec<ProfiledColumn>,
    pub blocks: Vec<CollectedBlock>,
    pub discovered_looker_urls: Vec<String>,
    pub discovered_google_refs: Vec<(String, String)>,
    pub discovered_bq_sources: Vec<String>,
    pub sensitivity_flags: Value,
}

async fn atlas_https_json(
    method: reqwest::Method,
    raw_url: &str,
    headers: HeaderMap,
    json_body: Option<&Value>,
) -> Result<(u16, Value), String> {
    let (host, rebuilt) = parse_target(raw_url).map_err(|e| format!("URL 검증 실패: {}", e.reason))?;
    if !ATLAS_ALLOWED_HOSTS.contains(&host.as_str()) {
        return Err(format!("허용되지 않은 외부 API 호스트: {host}"));
    }
    let ip = resolve_public_ip(&host)
        .await
        .map_err(|e| format!("DNS/IP 보안 검증 실패({host}): {}", e.reason))?;

    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(Policy::none())
        .https_only(true)
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(25))
        .resolve(&host, SocketAddr::new(ip, 443))
        .build()
        .map_err(|e| format!("HTTP 클라이언트 생성 실패: {e}"))?;

    let mut req = client.request(method, &rebuilt).headers(headers);
    req = req.header(USER_AGENT, ATLAS_USER_AGENT);
    if let Some(body) = json_body {
        req = req
            .header(CONTENT_TYPE, "application/json")
            .body(body.to_string());
    }

    let mut resp = req
        .send()
        .await
        .map_err(|e| format!("외부 API 요청 실패({host}): {e}"))?;
    let status = resp.status().as_u16();
    let mut buf = Vec::new();
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| format!("응답 수신 실패({host}): {e}"))?
    {
        if buf.len() + chunk.len() > MAX_RESPONSE_BYTES {
            return Err("외부 API 응답 크기가 16MiB를 초과했습니다".to_string());
        }
        buf.extend_from_slice(&chunk);
    }
    let parsed: Value = serde_json::from_slice(&buf).unwrap_or_else(|_| json!({ "raw": String::from_utf8_lossy(&buf).to_string() }));
    Ok((status, parsed))
}

async fn atlas_https_form(raw_url: &str, form_pairs: &[(&str, &str)]) -> Result<(u16, Value), String> {
    let (host, rebuilt) = parse_target(raw_url).map_err(|e| format!("URL 검증 실패: {}", e.reason))?;
    if !ATLAS_ALLOWED_HOSTS.contains(&host.as_str()) {
        return Err(format!("허용되지 않은 OAuth 호스트: {host}"));
    }
    let ip = resolve_public_ip(&host)
        .await
        .map_err(|e| format!("DNS/IP 보안 검증 실패({host}): {}", e.reason))?;
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(Policy::none())
        .https_only(true)
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(20))
        .resolve(&host, SocketAddr::new(ip, 443))
        .build()
        .map_err(|e| format!("HTTP 클라이언트 생성 실패: {e}"))?;

    let mut encoded = String::new();
    for (idx, (k, v)) in form_pairs.iter().enumerate() {
        if idx > 0 {
            encoded.push('&');
        }
        encoded.push_str(&pct_encode(k));
        encoded.push('=');
        encoded.push_str(&pct_encode(v));
    }

    let mut resp = client
        .post(&rebuilt)
        .header(USER_AGENT, ATLAS_USER_AGENT)
        .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(encoded)
        .send()
        .await
        .map_err(|e| format!("OAuth 토큰 요청 실패: {e}"))?;
    let status = resp.status().as_u16();
    let mut buf = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(|e| format!("OAuth 응답 실패: {e}"))? {
        if buf.len() + chunk.len() > 1024 * 1024 {
            return Err("OAuth 응답 크기 초과".to_string());
        }
        buf.extend_from_slice(&chunk);
    }
    let parsed: Value = serde_json::from_slice(&buf).unwrap_or_else(|_| json!({}));
    Ok((status, parsed))
}

fn pct_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn bearer_headers(token: &str) -> Result<HeaderMap, String> {
    let mut h = HeaderMap::new();
    let hv = HeaderValue::from_str(&format!("Bearer {}", token.trim()))
        .map_err(|_| "올바르지 않은 토큰 헤더".to_string())?;
    h.insert(AUTHORIZATION, hv);
    Ok(h)
}

// --- 1. Notion API v1 ---

fn notion_headers(token: &str) -> Result<HeaderMap, String> {
    let mut h = bearer_headers(token)?;
    h.insert(
        HeaderName::from_static("notion-version"),
        HeaderValue::from_static("2022-06-28"),
    );
    Ok(h)
}

fn notion_rich_text_plain(arr: Option<&Value>) -> String {
    arr.and_then(|v| v.as_array())
        .map(|items| {
            items
                .iter()
                .filter_map(|x| x.get("plain_text").and_then(|t| t.as_str()))
                .collect::<Vec<_>>()
                .join("")
        })
        .unwrap_or_default()
}

fn notion_object_title(obj: &Value) -> String {
    if let Some(title_arr) = obj.get("title") {
        let s = notion_rich_text_plain(Some(title_arr));
        if !s.is_empty() {
            return s;
        }
    }
    if let Some(props) = obj.get("properties").and_then(|v| v.as_object()) {
        for prop in props.values() {
            if prop.get("type").and_then(|v| v.as_str()) == Some("title") {
                let s = notion_rich_text_plain(prop.get("title"));
                if !s.is_empty() {
                    return s;
                }
            }
        }
    }
    obj.get("id")
        .and_then(|v| v.as_str())
        .unwrap_or("Untitled Notion")
        .to_string()
}

pub fn parse_notion_property_value(prop: &Value) -> String {
    match prop.get("type").and_then(|v| v.as_str()).unwrap_or("") {
        "title" => notion_rich_text_plain(prop.get("title")),
        "rich_text" => notion_rich_text_plain(prop.get("rich_text")),
        "number" => prop
            .get("number")
            .and_then(|v| v.as_f64())
            .map(|n| if (n.fract()).abs() < 1e-9 { format!("{n:.0}") } else { format!("{n}") })
            .unwrap_or_default(),
        "select" => prop
            .get("select")
            .and_then(|s| s.get("name"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        "status" => prop
            .get("status")
            .and_then(|s| s.get("name"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        "multi_select" => prop
            .get("multi_select")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|s| s.get("name").and_then(|n| n.as_str()))
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .unwrap_or_default(),
        "date" => prop
            .get("date")
            .and_then(|d| d.get("start"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        "checkbox" => prop
            .get("checkbox")
            .and_then(|v| v.as_bool())
            .map(|b| if b { "Y" } else { "N" }.to_string())
            .unwrap_or_default(),
        "url" => prop.get("url").and_then(|v| v.as_str()).unwrap_or("").to_string(),
        "email" => prop.get("email").and_then(|v| v.as_str()).unwrap_or("").to_string(),
        "people" => prop
            .get("people")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|p| p.get("name").and_then(|n| n.as_str()))
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .unwrap_or_default(),
        "formula" => prop
            .get("formula")
            .and_then(|f| {
                f.get("string")
                    .and_then(|v| v.as_str().map(str::to_string))
                    .or_else(|| f.get("number").and_then(|v| v.as_f64()).map(|n| format!("{n}")))
            })
            .unwrap_or_default(),
        _ => String::new(),
    }
}

pub fn parse_notion_database_query_to_asset(db_obj: &Value, rows_resp: &Value) -> CollectedAsset {
    let ext_id = db_obj.get("id").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let url = db_obj.get("url").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let title = notion_object_title(db_obj);
    let results = rows_resp
        .get("results")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();

    let mut header_names: Vec<String> = Vec::new();
    if let Some(props) = db_obj.get("properties").and_then(|v| v.as_object()) {
        for k in props.keys() {
            header_names.push(k.clone());
        }
    } else if let Some(first) = results.first().and_then(|r| r.get("properties")).and_then(|v| v.as_object()) {
        for k in first.keys() {
            header_names.push(k.clone());
        }
    }

    let mut matrix = Vec::new();
    if !header_names.is_empty() {
        matrix.push(header_names.clone());
        for row_obj in &results {
            let props = row_obj.get("properties").and_then(|v| v.as_object());
            let mut row_vals = Vec::with_capacity(header_names.len());
            for col in &header_names {
                let val = props
                    .and_then(|p| p.get(col))
                    .map(parse_notion_property_value)
                    .unwrap_or_default();
                row_vals.push(val);
            }
            matrix.push(row_vals);
        }
    }
    let profiled = profile_2d_table("Notion DB", &matrix);
    let combined = format!("{title}\n{}", profiled.plain_text);
    let mut months = extract_period_months(&combined);
    for m in &profiled.period_months {
        if !months.contains(m) {
            months.push(m.clone());
        }
    }
    months.sort();
    months.dedup();
    let (pmin, pmax) = period_bounds(&months);
    let topics = classify_topics(&combined);

    let block = CollectedBlock {
        block_index: 0,
        block_kind: "notion_db_table".to_string(),
        block_title: title.clone(),
        location_label: format!("Notion DB ({}행)", profiled.data_rows.len()),
        headers_json: json!(profiled.headers),
        rows_json: json!(profiled.data_rows),
        plain_text: profiled.plain_text.clone(),
        period_months: months.clone(),
        topic_tags: topics.clone(),
        row_count: profiled.data_rows.len() as i32,
    };

    CollectedAsset {
        source_system: "notion_db".to_string(),
        external_id: ext_id,
        external_url: url,
        folder_trail: "Notion Workspace".to_string(),
        title,
        summary: format!("Notion 데이터베이스 {}행", block.row_count),
        doc_genre: "kpi_mart".to_string(),
        work_status: "active".to_string(),
        period_min: pmin,
        period_max: pmax,
        covered_months: months,
        topic_tags: topics,
        sheet_or_tab_names: vec!["Database".to_string()],
        columns: profiled.columns,
        blocks: vec![block],
        discovered_looker_urls: extract_looker_studio_urls(&combined),
        discovered_google_refs: extract_google_workspace_urls(&combined)
            .into_iter()
            .map(|(k, id)| (k.to_string(), id))
            .collect(),
        discovered_bq_sources: Vec::new(),
        sensitivity_flags: json!(profiled.sensitivity_flags),
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NotionOAuthTokenResult {
    pub access_token: String,
    pub workspace_name: String,
    pub workspace_id: String,
    pub bot_id: String,
    pub owner_name: String,
    pub owner_email: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NotionAccessibleItem {
    pub id: String,
    pub id_compact: String,
    pub object_type: String,
    pub title: String,
    pub url: String,
    pub last_edited_time: String,
    pub parent_type: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NotionDiscoverReport {
    pub bot_name: String,
    pub workspace_name: String,
    pub owner_email: String,
    pub accessible_count: usize,
    pub items: Vec<NotionAccessibleItem>,
}

pub const NOTION_ROOT_ACCESS_DENIED_PREFIX: &str = "NOTION_ROOT_ACCESS_DENIED:";

pub fn validate_oauth_redirect_uri(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 512 {
        return Err("리디렉션 URI 길이가 올바르지 않습니다".to_string());
    }
    if trimmed.contains('#')
        || trimmed.contains('*')
        || trimmed.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err("리디렉션 URI에 공백, 프래그먼트(#), 와일드카드(*)를 포함할 수 없습니다".to_string());
    }
    if let Some(rest) = trimmed.strip_prefix("https://") {
        let host_port = rest.split('/').next().unwrap_or("");
        if host_port.is_empty() || !host_port.contains('.') {
            return Err("HTTPS 리디렉션 URI의 도메인이 올바르지 않습니다".to_string());
        }
        return Ok(trimmed.to_string());
    }
    if let Some(rest) = trimmed.strip_prefix("http://") {
        let host_port = rest.split('/').next().unwrap_or("");
        let host = host_port.split(':').next().unwrap_or("").to_ascii_lowercase();
        if host == "localhost" || host == "127.0.0.1" {
            return Ok(trimmed.to_string());
        }
    }
    Err("리디렉션 URI는 https:// 도메인 또는 로컬 테스트용 http://localhost / http://127.0.0.1 만 허용됩니다".to_string())
}

pub fn build_notion_oauth_authorize_url(
    client_id: &str,
    redirect_uri: &str,
    state: &str,
) -> String {
    format!(
        "https://api.notion.com/v1/oauth/authorize?client_id={}&response_type=code&owner=user&redirect_uri={}&state={}",
        pct_encode(client_id.trim()),
        pct_encode(redirect_uri.trim()),
        pct_encode(state.trim()),
    )
}

pub async fn exchange_notion_oauth_code(
    client_id: &str,
    client_secret: &str,
    code: &str,
    redirect_uri: &str,
) -> Result<NotionOAuthTokenResult, String> {
    let basic_raw = format!("{}:{}", client_id.trim(), client_secret.trim());
    let basic_b64 = BASE64_STANDARD.encode(basic_raw.as_bytes());
    let mut h = HeaderMap::new();
    let hv = HeaderValue::from_str(&format!("Basic {basic_b64}"))
        .map_err(|_| "올바르지 않은 OAuth 클라이언트 헤더".to_string())?;
    h.insert(AUTHORIZATION, hv);
    h.insert(
        HeaderName::from_static("notion-version"),
        HeaderValue::from_static("2022-06-28"),
    );

    let payload = json!({
        "grant_type": "authorization_code",
        "code": code.trim(),
        "redirect_uri": redirect_uri.trim(),
    });
    let (status, body) = atlas_https_json(
        reqwest::Method::POST,
        "https://api.notion.com/v1/oauth/token",
        h,
        Some(&payload),
    )
    .await?;
    if status != 200 {
        let code_str = body
            .get("error")
            .and_then(|v| v.as_str())
            .unwrap_or("oauth_error");
        let desc = body
            .get("error_description")
            .and_then(|v| v.as_str())
            .or_else(|| body.get("message").and_then(|v| v.as_str()))
            .unwrap_or("토큰 교환 실패");
        return Err(format!("Notion OAuth 토큰 교환 실패 (HTTP {status} · {code_str}: {desc})"));
    }

    let access_token = body
        .get("access_token")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .unwrap_or("")
        .to_string();
    if access_token.is_empty() {
        return Err("Notion OAuth 응답에 access_token이 없습니다".to_string());
    }
    let owner_user = body
        .get("owner")
        .and_then(|o| o.get("user"));
    let owner_name = owner_user
        .and_then(|u| u.get("name"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let owner_email = owner_user
        .and_then(|u| u.get("person"))
        .and_then(|p| p.get("email"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    Ok(NotionOAuthTokenResult {
        access_token,
        workspace_name: body
            .get("workspace_name")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        workspace_id: body
            .get("workspace_id")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        bot_id: body
            .get("bot_id")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        owner_name,
        owner_email,
    })
}

pub async fn test_notion_connection(token: &str) -> Result<String, String> {
    let h = notion_headers(token)?;
    let (status, body) = atlas_https_json(
        reqwest::Method::GET,
        "https://api.notion.com/v1/users/me",
        h,
        None,
    )
    .await?;
    if status != 200 {
        return Err(format!("Notion 인증 실패 (HTTP {status})"));
    }
    let name = body
        .get("name")
        .and_then(|v| v.as_str())
        .unwrap_or("Notion Bot");
    let ws = body
        .get("bot")
        .and_then(|b| b.get("workspace_name"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    if ws.is_empty() {
        Ok(name.to_string())
    } else {
        Ok(format!("{name} ({ws})"))
    }
}

pub async fn discover_notion_accessible_items(
    token: &str,
    max_items: usize,
) -> Result<NotionDiscoverReport, String> {
    let h = notion_headers(token)?;
    let (me_status, me_body) = atlas_https_json(
        reqwest::Method::GET,
        "https://api.notion.com/v1/users/me",
        h.clone(),
        None,
    )
    .await?;
    if me_status != 200 {
        return Err(format!("Notion 토큰 인증 실패 (HTTP {me_status})"));
    }
    let bot_name = me_body
        .get("name")
        .and_then(|v| v.as_str())
        .unwrap_or("Notion Integration")
        .to_string();
    let workspace_name = me_body
        .get("bot")
        .and_then(|b| b.get("workspace_name"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let owner_email = me_body
        .get("bot")
        .and_then(|b| b.get("owner"))
        .and_then(|o| o.get("user"))
        .and_then(|u| u.get("person"))
        .and_then(|p| p.get("email"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    let cap = max_items.clamp(1, 100);
    let req_body = json!({
        "page_size": cap.min(50),
        "sort": { "direction": "descending", "timestamp": "last_edited_time" }
    });
    let (s_status, s_body) = atlas_https_json(
        reqwest::Method::POST,
        "https://api.notion.com/v1/search",
        h,
        Some(&req_body),
    )
    .await?;
    if s_status != 200 {
        return Err(format!("Notion 페이지 목록 조회 실패 (HTTP {s_status})"));
    }
    let mut items = Vec::new();
    if let Some(arr) = s_body.get("results").and_then(|v| v.as_array()) {
        for obj in arr.iter().take(cap) {
            let ext_id = obj
                .get("id")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            if ext_id.is_empty() {
                continue;
            }
            let id_compact: String = ext_id
                .chars()
                .filter(|c| c.is_ascii_hexdigit())
                .map(|c| c.to_ascii_lowercase())
                .collect();
            let object_type = obj
                .get("object")
                .and_then(|v| v.as_str())
                .unwrap_or("page")
                .to_string();
            let title = notion_object_title(obj);
            let url = obj
                .get("url")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let last_edited_time = obj
                .get("last_edited_time")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let parent_type = obj
                .get("parent")
                .and_then(|p| p.get("type"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            items.push(NotionAccessibleItem {
                id: ext_id,
                id_compact,
                object_type,
                title,
                url,
                last_edited_time,
                parent_type,
            });
        }
    }
    Ok(NotionDiscoverReport {
        bot_name,
        workspace_name,
        owner_email,
        accessible_count: items.len(),
        items,
    })
}

fn extract_notion_page_props_summary(page_obj: &Value) -> String {
    let Some(props) = page_obj.get("properties").and_then(|v| v.as_object()) else {
        return String::new();
    };
    let mut lines = Vec::new();
    for (k, v) in props {
        let ptype = v.get("type").and_then(|x| x.as_str()).unwrap_or("");
        if ptype == "title" {
            continue;
        }
        let low = k.to_ascii_lowercase();
        if ["phone", "email", "연락처", "이메일", "전화", "주민", "환자"]
            .iter()
            .any(|p| low.contains(p))
        {
            continue;
        }
        let val = parse_notion_property_value(v);
        if !val.trim().is_empty() {
            lines.push(format!("- {k}: {}", val.trim()));
        }
        if lines.len() >= 10 {
            break;
        }
    }
    lines.join("\n")
}

async fn collect_notion_page_blocks(
    h: &HeaderMap,
    page_id: &str,
    trail: &str,
    queue: &mut std::collections::VecDeque<(String, String, bool)>,
) -> Vec<String> {
    let mut text_lines = Vec::new();
    let mut blk_cursor: Option<String> = None;
    let mut nested_budget: usize = 20;
    for _page_iter in 0..5 {
        let b_url = match blk_cursor {
            Some(ref c) => format!(
                "https://api.notion.com/v1/blocks/{page_id}/children?page_size=100&start_cursor={c}"
            ),
            None => format!("https://api.notion.com/v1/blocks/{page_id}/children?page_size=100"),
        };
        let Ok((bs, bbody)) = atlas_https_json(reqwest::Method::GET, &b_url, h.clone(), None).await
        else {
            break;
        };
        if bs != 200 {
            break;
        }
        if let Some(blocks) = bbody.get("results").and_then(|v| v.as_array()) {
            for b in blocks {
                let btype = b.get("type").and_then(|v| v.as_str()).unwrap_or("");
                let bid = b.get("id").and_then(|v| v.as_str()).unwrap_or("");
                if btype == "child_page" && !bid.is_empty() {
                    queue.push_back((bid.to_string(), trail.to_string(), false));
                    if let Some(ct) = b
                        .get("child_page")
                        .and_then(|c| c.get("title"))
                        .and_then(|v| v.as_str())
                    {
                        text_lines.push(format!("- [하위 페이지] {ct}"));
                    }
                    continue;
                }
                if btype == "child_database" && !bid.is_empty() {
                    queue.push_back((bid.to_string(), trail.to_string(), true));
                    if let Some(ct) = b
                        .get("child_database")
                        .and_then(|c| c.get("title"))
                        .and_then(|v| v.as_str())
                    {
                        text_lines.push(format!("- [하위 DB] {ct}"));
                    }
                    continue;
                }
                if btype == "table" && !bid.is_empty() && nested_budget > 0 {
                    nested_budget -= 1;
                    let t_url = format!(
                        "https://api.notion.com/v1/blocks/{bid}/children?page_size=100"
                    );
                    if let Ok((200, tbody)) =
                        atlas_https_json(reqwest::Method::GET, &t_url, h.clone(), None).await
                    {
                        if let Some(trows) = tbody.get("results").and_then(|v| v.as_array()) {
                            for (r_idx, tr) in trows.iter().enumerate() {
                                if let Some(cells) = tr
                                    .get("table_row")
                                    .and_then(|x| x.get("cells"))
                                    .and_then(|v| v.as_array())
                                {
                                    let vals: Vec<String> = cells
                                        .iter()
                                        .map(|c| {
                                            notion_rich_text_plain(Some(c))
                                                .replace('|', "/")
                                                .replace('\n', " ")
                                        })
                                        .collect();
                                    text_lines.push(format!("| {} |", vals.join(" | ")));
                                    if r_idx == 0 {
                                        let sep = vec!["---"; vals.len()].join(" | ");
                                        text_lines.push(format!("| {sep} |"));
                                    }
                                }
                            }
                        }
                    }
                    continue;
                }
                let has_children = b
                    .get("has_children")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                if let Some(inner) = b.get(btype) {
                    let line = notion_rich_text_plain(inner.get("rich_text"));
                    if !line.is_empty() {
                        text_lines.push(line);
                    }
                }
                if has_children
                    && !bid.is_empty()
                    && nested_budget > 0
                    && matches!(
                        btype,
                        "column_list" | "column" | "synced_block" | "toggle" | "callout"
                    )
                {
                    nested_budget -= 1;
                    let n_url = format!(
                        "https://api.notion.com/v1/blocks/{bid}/children?page_size=50"
                    );
                    if let Ok((200, nbody)) =
                        atlas_https_json(reqwest::Method::GET, &n_url, h.clone(), None).await
                    {
                        if let Some(nblocks) = nbody.get("results").and_then(|v| v.as_array()) {
                            for nb in nblocks {
                                let nbtype = nb.get("type").and_then(|v| v.as_str()).unwrap_or("");
                                let nbid = nb.get("id").and_then(|v| v.as_str()).unwrap_or("");
                                if nbtype == "child_page" && !nbid.is_empty() {
                                    queue.push_back((nbid.to_string(), trail.to_string(), false));
                                } else if nbtype == "child_database" && !nbid.is_empty() {
                                    queue.push_back((nbid.to_string(), trail.to_string(), true));
                                } else if nbtype == "column" && !nbid.is_empty() && nested_budget > 0 {
                                    nested_budget -= 1;
                                    let c_url = format!(
                                        "https://api.notion.com/v1/blocks/{nbid}/children?page_size=50"
                                    );
                                    if let Ok((200, cbody)) = atlas_https_json(
                                        reqwest::Method::GET,
                                        &c_url,
                                        h.clone(),
                                        None,
                                    )
                                    .await
                                    {
                                        if let Some(cblocks) =
                                            cbody.get("results").and_then(|v| v.as_array())
                                        {
                                            for cb in cblocks {
                                                let cbtype = cb
                                                    .get("type")
                                                    .and_then(|v| v.as_str())
                                                    .unwrap_or("");
                                                let cbid = cb
                                                    .get("id")
                                                    .and_then(|v| v.as_str())
                                                    .unwrap_or("");
                                                if cbtype == "child_page" && !cbid.is_empty() {
                                                    queue.push_back((
                                                        cbid.to_string(),
                                                        trail.to_string(),
                                                        false,
                                                    ));
                                                } else if cbtype == "child_database"
                                                    && !cbid.is_empty()
                                                {
                                                    queue.push_back((
                                                        cbid.to_string(),
                                                        trail.to_string(),
                                                        true,
                                                    ));
                                                } else if let Some(cinner) = cb.get(cbtype) {
                                                    let cl = notion_rich_text_plain(
                                                        cinner.get("rich_text"),
                                                    );
                                                    if !cl.is_empty() {
                                                        text_lines.push(cl);
                                                    }
                                                }
                                            }
                                        }
                                    }
                                } else if let Some(ninner) = nb.get(nbtype) {
                                    let nl = notion_rich_text_plain(ninner.get("rich_text"));
                                    if !nl.is_empty() {
                                        text_lines.push(nl);
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        let has_more = bbody
            .get("has_more")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        blk_cursor = bbody
            .get("next_cursor")
            .and_then(|v| v.as_str())
            .map(str::to_string);
        if !has_more || blk_cursor.is_none() {
            break;
        }
    }
    text_lines
}

pub async fn sync_notion_workspace(token: &str, max_items: usize) -> Result<Vec<CollectedAsset>, String> {
    let h = notion_headers(token)?;
    let mut assets = Vec::new();
    let mut cursor: Option<String> = None;

    while assets.len() < max_items {
        let mut req_body = json!({
            "page_size": 50.min(max_items - assets.len()),
            "sort": { "direction": "descending", "timestamp": "last_edited_time" }
        });
        if let Some(ref c) = cursor {
            req_body["start_cursor"] = json!(c);
        }
        let (status, resp) = atlas_https_json(
            reqwest::Method::POST,
            "https://api.notion.com/v1/search",
            h.clone(),
            Some(&req_body),
        )
        .await?;
        if status != 200 {
            return Err(format!("Notion search 실패 (HTTP {status})"));
        }
        let results = resp
            .get("results")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        if results.is_empty() {
            break;
        }
        for obj in &results {
            if assets.len() >= max_items {
                break;
            }
            let kind = obj.get("object").and_then(|v| v.as_str()).unwrap_or("");
            let ext_id = obj.get("id").and_then(|v| v.as_str()).unwrap_or("").to_string();
            if ext_id.is_empty() {
                continue;
            }
            if kind == "database" {
                let q_url = format!("https://api.notion.com/v1/databases/{ext_id}/query");
                let (qs, qbody) = atlas_https_json(
                    reqwest::Method::POST,
                    &q_url,
                    h.clone(),
                    Some(&json!({ "page_size": 100 })),
                )
                .await?;
                if qs == 200 {
                    assets.push(parse_notion_database_query_to_asset(obj, &qbody));
                }
            } else if kind == "page" {
                let mut dummy_q = std::collections::VecDeque::new();
                let title = notion_object_title(obj);
                let url = obj.get("url").and_then(|v| v.as_str()).unwrap_or("").to_string();
                let props_md = extract_notion_page_props_summary(obj);
                let text_lines = collect_notion_page_blocks(&h, &ext_id, &title, &mut dummy_q).await;
                let mut parts = Vec::new();
                if !props_md.is_empty() {
                    parts.push(format!("## 속성 요약\n{props_md}"));
                }
                let body_joined = text_lines.join("\n");
                if !body_joined.trim().is_empty() {
                    parts.push(body_joined);
                }
                let plain = if parts.is_empty() {
                    format!("{title} (내용 블록 없음)")
                } else {
                    parts.join("\n\n")
                };
                let combined = format!("{title}\n{plain}");
                let months = extract_period_months(&combined);
                let (pmin, pmax) = period_bounds(&months);
                let topics = classify_topics(&combined);
                let sens = scan_text_sensitive(&combined);
                let summary: String = plain.chars().take(180).collect();

                assets.push(CollectedAsset {
                    source_system: "notion_page".to_string(),
                    external_id: ext_id,
                    external_url: url,
                    folder_trail: "Notion 접근 가능 페이지".to_string(),
                    title: title.clone(),
                    summary,
                    doc_genre: "meeting_handover".to_string(),
                    work_status: "active".to_string(),
                    period_min: pmin,
                    period_max: pmax,
                    covered_months: months.clone(),
                    topic_tags: topics.clone(),
                    sheet_or_tab_names: Vec::new(),
                    columns: Vec::new(),
                    blocks: vec![CollectedBlock {
                        block_index: 0,
                        block_kind: "notion_section".to_string(),
                        block_title: title,
                        location_label: "본문".to_string(),
                        headers_json: json!([]),
                        rows_json: json!([]),
                        plain_text: plain,
                        period_months: months,
                        topic_tags: topics,
                        row_count: 0,
                    }],
                    discovered_looker_urls: extract_looker_studio_urls(&combined),
                    discovered_google_refs: extract_google_workspace_urls(&combined)
                        .into_iter()
                        .map(|(k, id)| (k.to_string(), id))
                        .collect(),
                    discovered_bq_sources: Vec::new(),
                    sensitivity_flags: json!(sens),
                });
            }
        }
        let has_more = resp.get("has_more").and_then(|v| v.as_bool()).unwrap_or(false);
        cursor = resp
            .get("next_cursor")
            .and_then(|v| v.as_str())
            .map(str::to_string);
        if !has_more || cursor.is_none() {
            break;
        }
    }
    Ok(assets)
}

fn format_notion_uuid_dashed(raw_id: &str) -> String {
    let hex_only: String = raw_id
        .chars()
        .filter(|c| c.is_ascii_hexdigit())
        .map(|c| c.to_ascii_lowercase())
        .collect();
    if hex_only.len() == 32 {
        format!(
            "{}-{}-{}-{}-{}",
            &hex_only[0..8],
            &hex_only[8..12],
            &hex_only[12..16],
            &hex_only[16..20],
            &hex_only[20..32]
        )
    } else {
        raw_id.trim().to_string()
    }
}

/// Crawls a specific Notion root page and its descendant child_page / child_database subtree (read-only BFS).
pub async fn sync_notion_subtree(
    token: &str,
    root_page_id: &str,
    max_items: usize,
) -> Result<Vec<CollectedAsset>, String> {
    let h = notion_headers(token)?;
    let root_uuid = format_notion_uuid_dashed(root_page_id);
    let mut assets = Vec::new();
    let mut visited = std::collections::HashSet::new();
    let mut queue = std::collections::VecDeque::new();
    queue.push_back((root_uuid.clone(), String::new(), false));

    while let Some((node_id, parent_trail, is_db)) = queue.pop_front() {
        if assets.len() >= max_items {
            break;
        }
        let norm_key = node_id.replace('-', "").to_ascii_lowercase();
        if !visited.insert(norm_key) {
            continue;
        }

        if is_db {
            let db_url = format!("https://api.notion.com/v1/databases/{node_id}");
            let (ds, db_obj) =
                atlas_https_json(reqwest::Method::GET, &db_url, h.clone(), None).await?;
            if ds != 200 {
                continue;
            }
            let q_url = format!("https://api.notion.com/v1/databases/{node_id}/query");
            let (qs, qbody) = atlas_https_json(
                reqwest::Method::POST,
                &q_url,
                h.clone(),
                Some(&json!({ "page_size": 100 })),
            )
            .await?;
            if qs == 200 {
                let mut asset = parse_notion_database_query_to_asset(&db_obj, &qbody);
                if !parent_trail.is_empty() {
                    asset.folder_trail = parent_trail;
                }
                assets.push(asset);
            }
            continue;
        }

        let p_url = format!("https://api.notion.com/v1/pages/{node_id}");
        let (ps, page_obj) =
            atlas_https_json(reqwest::Method::GET, &p_url, h.clone(), None).await?;
        if ps != 200 {
            if node_id == root_uuid {
                // If root ID is actually a Notion Database (400/404 on /pages), try /databases/{id} transparently
                let db_url = format!("https://api.notion.com/v1/databases/{node_id}");
                if let Ok((200, db_obj)) =
                    atlas_https_json(reqwest::Method::GET, &db_url, h.clone(), None).await
                {
                    let q_url = format!("https://api.notion.com/v1/databases/{node_id}/query");
                    if let Ok((200, qbody)) = atlas_https_json(
                        reqwest::Method::POST,
                        &q_url,
                        h.clone(),
                        Some(&json!({ "page_size": 100 })),
                    )
                    .await
                    {
                        let db_title = notion_object_title(&db_obj);
                        let mut asset = parse_notion_database_query_to_asset(&db_obj, &qbody);
                        asset.folder_trail = db_title.clone();
                        assets.push(asset);
                        if let Some(rows) = qbody.get("results").and_then(|v| v.as_array()) {
                            for r in rows {
                                if let Some(rid) = r.get("id").and_then(|v| v.as_str()) {
                                    queue.push_back((rid.to_string(), db_title.clone(), false));
                                }
                            }
                        }
                        continue;
                    }
                }
                return Err(format!(
                    "{NOTION_ROOT_ACCESS_DENIED_PREFIX}노션 루트 페이지({root_page_id})에 접근할 수 없습니다 (HTTP {ps}). 노션 OAuth로 해당 페이지를 허용하거나, 페이지 우측 상단 '··· → 연결'에 통합 앱을 추가하거나, '접근 가능 페이지 전체 수집'을 사용하세요."
                ));
            }
            continue;
        }
        let title = notion_object_title(&page_obj);
        let url = page_obj
            .get("url")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let trail = if parent_trail.is_empty() {
            title.clone()
        } else {
            format!("{parent_trail} / {title}")
        };

        let props_md = extract_notion_page_props_summary(&page_obj);
        let text_lines = collect_notion_page_blocks(&h, &node_id, &trail, &mut queue).await;
        let mut parts = Vec::new();
        if !props_md.is_empty() {
            parts.push(format!("## 속성 요약\n{props_md}"));
        }
        let body_joined = text_lines.join("\n");
        if !body_joined.trim().is_empty() {
            parts.push(body_joined);
        }
        let plain = if parts.is_empty() {
            format!("{title} (내용 블록 없음)")
        } else {
            parts.join("\n\n")
        };
        let combined = format!("{title}\n{plain}");
        let months = extract_period_months(&combined);
        let (pmin, pmax) = period_bounds(&months);
        let topics = classify_topics(&combined);
        let sens = scan_text_sensitive(&combined);
        let summary: String = plain.chars().take(180).collect();

        assets.push(CollectedAsset {
            source_system: "notion_page".to_string(),
            external_id: node_id,
            external_url: url,
            folder_trail: trail,
            title: title.clone(),
            summary,
            doc_genre: "meeting_handover".to_string(),
            work_status: "active".to_string(),
            period_min: pmin,
            period_max: pmax,
            covered_months: months.clone(),
            topic_tags: topics.clone(),
            sheet_or_tab_names: Vec::new(),
            columns: Vec::new(),
            blocks: vec![CollectedBlock {
                block_index: 0,
                block_kind: "notion_section".to_string(),
                block_title: title,
                location_label: "본문".to_string(),
                headers_json: json!([]),
                rows_json: json!([]),
                plain_text: plain,
                period_months: months,
                topic_tags: topics,
                row_count: 0,
            }],
            discovered_looker_urls: extract_looker_studio_urls(&combined),
            discovered_google_refs: extract_google_workspace_urls(&combined)
                .into_iter()
                .map(|(k, id)| (k.to_string(), id))
                .collect(),
            discovered_bq_sources: Vec::new(),
            sensitivity_flags: json!(sens),
        });
    }

    Ok(assets)
}

// --- 2. Google OAuth 2.0 PKCE & Service Account ---

pub fn build_google_oauth_authorize_url(
    client_id: &str,
    redirect_uri: &str,
    state: &str,
    code_challenge: &str,
) -> String {
    let scope = GOOGLE_READONLY_SCOPES.join(" ");
    format!(
        "https://accounts.google.com/o/oauth2/v2/auth?client_id={}&redirect_uri={}&response_type=code&scope={}&access_type=offline&prompt=consent&include_granted_scopes=true&state={}&code_challenge={}&code_challenge_method=S256",
        pct_encode(client_id),
        pct_encode(redirect_uri),
        pct_encode(&scope),
        pct_encode(state),
        pct_encode(code_challenge),
    )
}

pub async fn exchange_google_oauth_code(
    client_id: &str,
    client_secret: Option<&str>,
    code: &str,
    code_verifier: &str,
    redirect_uri: &str,
) -> Result<Value, String> {
    let mut pairs = vec![
        ("grant_type", "authorization_code"),
        ("client_id", client_id),
        ("code", code),
        ("code_verifier", code_verifier),
        ("redirect_uri", redirect_uri),
    ];
    if let Some(sec) = client_secret {
        if !sec.is_empty() {
            pairs.push(("client_secret", sec));
        }
    }
    let (status, body) = atlas_https_form("https://oauth2.googleapis.com/token", &pairs).await?;
    if status != 200 {
        return Err(format!("Google OAuth 토큰 교환 실패 (HTTP {status})"));
    }
    Ok(body)
}

pub async fn refresh_google_oauth_token(
    client_id: &str,
    client_secret: Option<&str>,
    refresh_token: &str,
) -> Result<String, String> {
    let mut pairs = vec![
        ("grant_type", "refresh_token"),
        ("client_id", client_id),
        ("refresh_token", refresh_token),
    ];
    if let Some(sec) = client_secret {
        if !sec.is_empty() {
            pairs.push(("client_secret", sec));
        }
    }
    let (status, body) = atlas_https_form("https://oauth2.googleapis.com/token", &pairs).await?;
    if status != 200 {
        return Err(format!("Google OAuth 토큰 갱신 실패 (HTTP {status})"));
    }
    body.get("access_token")
        .and_then(|v| v.as_str())
        .map(str::to_string)
        .ok_or_else(|| "Google OAuth access_token 누락".to_string())
}

pub async fn exchange_service_account_token(
    sa_json_str: &str,
    scopes: &[&str],
) -> Result<(String, String), String> {
    let sa: Value = serde_json::from_str(sa_json_str)
        .map_err(|_| "Service Account JSON 형식이 올바르지 않습니다".to_string())?;
    let client_email = sa
        .get("client_email")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "client_email 누락".to_string())?;
    let private_key = sa
        .get("private_key")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "private_key 누락".to_string())?;
    let project_id = sa
        .get("project_id")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let claims = json!({
        "iss": client_email,
        "scope": scopes.join(" "),
        "aud": "https://oauth2.googleapis.com/token",
        "iat": now,
        "exp": now + 3600,
    });
    let jwt = sign_rs256_jwt(private_key, &claims)?;
    let (status, body) = atlas_https_form(
        "https://oauth2.googleapis.com/token",
        &[
            ("grant_type", "urn:ietf:params:oauth:grant-type:jwt-bearer"),
            ("assertion", &jwt),
        ],
    )
    .await?;
    if status != 200 {
        return Err(format!("Google SA 토큰 발급 실패 (HTTP {status})"));
    }
    let tok = body
        .get("access_token")
        .and_then(|v| v.as_str())
        .map(str::to_string)
        .ok_or_else(|| "Google SA access_token 누락".to_string())?;
    Ok((tok, project_id))
}

// --- 3. Google Drive / Sheets / Slides / Docs Parsers & Fetchers ---

pub async fn list_drive_files(
    access_token: &str,
    folder_id_opt: Option<&str>,
    page_size: usize,
) -> Result<Vec<Value>, String> {
    let mut q_parts = vec!["trashed = false".to_string()];
    if let Some(fid) = folder_id_opt {
        let clean: String = fid
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
            .collect();
        if !clean.is_empty() {
            q_parts.push(format!("'{clean}' in parents"));
        }
    }
    let q = q_parts.join(" and ");
    let url = format!(
        "https://www.googleapis.com/drive/v3/files?q={}&fields=files(id,name,mimeType,modifiedTime,webViewLink,size)&pageSize={}&supportsAllDrives=true&includeItemsFromAllDrives=true",
        pct_encode(&q),
        page_size.clamp(1, 100)
    );
    let (status, body) =
        atlas_https_json(reqwest::Method::GET, &url, bearer_headers(access_token)?, None).await?;
    if status != 200 {
        return Err(format!("Google Drive 목록 조회 실패 (HTTP {status})"));
    }
    Ok(body
        .get("files")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default())
}

pub fn parse_google_sheets_batch_to_asset(
    spreadsheet_id: &str,
    meta_json: &Value,
    batch_json: &Value,
) -> CollectedAsset {
    let title = meta_json
        .get("properties")
        .and_then(|p| p.get("title"))
        .and_then(|v| v.as_str())
        .unwrap_or(spreadsheet_id)
        .to_string();
    let url = meta_json
        .get("spreadsheetUrl")
        .and_then(|v| v.as_str())
        .map(str::to_string)
        .unwrap_or_else(|| format!("https://docs.google.com/spreadsheets/d/{spreadsheet_id}"));

    let mut blocks = Vec::new();
    let mut columns = Vec::new();
    let mut tab_names = Vec::new();
    let mut all_months = Vec::new();
    let mut all_topics = Vec::new();
    let mut all_text = title.clone();

    if let Some(vrs) = batch_json.get("valueRanges").and_then(|v| v.as_array()) {
        for (idx, vr) in vrs.iter().enumerate() {
            let range_str = vr.get("range").and_then(|v| v.as_str()).unwrap_or("Sheet");
            let tab_name = range_str
                .split('!')
                .next()
                .unwrap_or("Sheet")
                .trim_matches('\'')
                .to_string();
            tab_names.push(tab_name.clone());

            let raw_rows: Vec<Vec<String>> = vr
                .get("values")
                .and_then(|v| v.as_array())
                .map(|rows| {
                    rows.iter()
                        .map(|r| {
                            r.as_array()
                                .map(|cells| {
                                    cells
                                        .iter()
                                        .map(|c| match c {
                                            Value::String(s) => s.clone(),
                                            Value::Number(n) => n.to_string(),
                                            Value::Bool(b) => b.to_string(),
                                            _ => String::new(),
                                        })
                                        .collect()
                                })
                                .unwrap_or_default()
                        })
                        .collect()
                })
                .unwrap_or_default();

            let profiled = profile_2d_table(&tab_name, &raw_rows);
            for m in &profiled.period_months {
                if !all_months.contains(m) {
                    all_months.push(m.clone());
                }
            }
            for t in &profiled.topic_tags {
                if !all_topics.contains(t) {
                    all_topics.push(t.clone());
                }
            }
            all_text.push('\n');
            all_text.push_str(&profiled.plain_text);
            columns.extend(profiled.columns);
            blocks.push(CollectedBlock {
                block_index: idx as i32,
                block_kind: "sheet_table".to_string(),
                block_title: tab_name.clone(),
                location_label: format!("{tab_name} ({}행)", profiled.data_rows.len()),
                headers_json: json!(profiled.headers),
                rows_json: json!(profiled.data_rows),
                plain_text: profiled.plain_text,
                period_months: profiled.period_months,
                topic_tags: profiled.topic_tags,
                row_count: profiled.data_rows.len() as i32,
            });
        }
    }

    all_months.sort();
    all_months.dedup();
    let (pmin, pmax) = period_bounds(&all_months);
    let sens = scan_text_sensitive(&all_text);

    CollectedAsset {
        source_system: "google_sheets".to_string(),
        external_id: spreadsheet_id.to_string(),
        external_url: url,
        folder_trail: "Google Drive".to_string(),
        title,
        summary: format!("Google Sheets {}개 탭 수집", tab_names.len()),
        doc_genre: "sheet_ledger".to_string(),
        work_status: "recurring".to_string(),
        period_min: pmin,
        period_max: pmax,
        covered_months: all_months,
        topic_tags: all_topics,
        sheet_or_tab_names: tab_names,
        columns,
        blocks,
        discovered_looker_urls: extract_looker_studio_urls(&all_text),
        discovered_google_refs: Vec::new(),
        discovered_bq_sources: Vec::new(),
        sensitivity_flags: json!(sens),
    }
}

pub async fn fetch_google_spreadsheet(
    access_token: &str,
    spreadsheet_id: &str,
) -> Result<CollectedAsset, String> {
    let clean_id: String = spreadsheet_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        .collect();
    if clean_id.is_empty() {
        return Err("올바르지 않은 Spreadsheet ID".to_string());
    }
    let meta_url = format!(
        "https://sheets.googleapis.com/v4/spreadsheets/{clean_id}?includeGridData=false"
    );
    let (ms, meta) = atlas_https_json(
        reqwest::Method::GET,
        &meta_url,
        bearer_headers(access_token)?,
        None,
    )
    .await?;
    if ms != 200 {
        return Err(format!("Google Sheets 메타 조회 실패 (HTTP {ms})"));
    }

    let mut ranges_query = String::new();
    if let Some(sheets) = meta.get("sheets").and_then(|v| v.as_array()) {
        for s in sheets.iter().take(30) {
            if let Some(t) = s
                .get("properties")
                .and_then(|p| p.get("title"))
                .and_then(|v| v.as_str())
            {
                let quoted = format!("'{}'!A1:AZ2000", t.replace('\'', "''"));
                ranges_query.push_str("&ranges=");
                ranges_query.push_str(&pct_encode(&quoted));
            }
        }
    }
    let batch_url = format!(
        "https://sheets.googleapis.com/v4/spreadsheets/{clean_id}/values:batchGet?valueRenderOption=FORMATTED_VALUE{ranges_query}"
    );
    let (bs, batch) = atlas_https_json(
        reqwest::Method::GET,
        &batch_url,
        bearer_headers(access_token)?,
        None,
    )
    .await?;
    if bs != 200 {
        return Err(format!("Google Sheets 값 조회 실패 (HTTP {bs})"));
    }
    Ok(parse_google_sheets_batch_to_asset(&clean_id, &meta, &batch))
}

fn extract_slides_text_elements(elems: Option<&Value>) -> String {
    let mut out = String::new();
    if let Some(arr) = elems.and_then(|v| v.as_array()) {
        for el in arr {
            if let Some(content) = el
                .get("textRun")
                .and_then(|t| t.get("content"))
                .and_then(|v| v.as_str())
            {
                out.push_str(content);
            }
        }
    }
    out.trim().to_string()
}

pub fn parse_google_presentation_to_asset(pres_id: &str, pres_json: &Value) -> CollectedAsset {
    let title = pres_json
        .get("title")
        .and_then(|v| v.as_str())
        .unwrap_or(pres_id)
        .to_string();
    let url = format!("https://docs.google.com/presentation/d/{pres_id}");
    let mut blocks = Vec::new();
    let mut columns = Vec::new();
    let mut all_text = title.clone();
    let mut b_idx = 0i32;

    if let Some(slides) = pres_json.get("slides").and_then(|v| v.as_array()) {
        for (s_idx, slide) in slides.iter().enumerate() {
            let mut slide_lines = Vec::new();
            if let Some(page_elems) = slide.get("pageElements").and_then(|v| v.as_array()) {
                for pe in page_elems {
                    if let Some(shape) = pe.get("shape") {
                        let txt = extract_slides_text_elements(
                            shape.get("text").and_then(|t| t.get("textElements")),
                        );
                        if !txt.is_empty() {
                            slide_lines.push(txt);
                        }
                    }
                    if let Some(table) = pe.get("table") {
                        let mut raw_rows = Vec::new();
                        if let Some(trows) = table.get("tableRows").and_then(|v| v.as_array()) {
                            for tr in trows {
                                let mut row_cells = Vec::new();
                                if let Some(tcells) = tr.get("tableCells").and_then(|v| v.as_array())
                                {
                                    for tc in tcells {
                                        let txt = extract_slides_text_elements(
                                            tc.get("text").and_then(|t| t.get("textElements")),
                                        );
                                        row_cells.push(txt);
                                    }
                                }
                                raw_rows.push(row_cells);
                            }
                        }
                        if !raw_rows.is_empty() {
                            let label = format!("슬라이드 {} 표", s_idx + 1);
                            let profiled = profile_2d_table(&label, &raw_rows);
                            columns.extend(profiled.columns);
                            blocks.push(CollectedBlock {
                                block_index: b_idx,
                                block_kind: "ppt_table".to_string(),
                                block_title: label.clone(),
                                location_label: label,
                                headers_json: json!(profiled.headers),
                                rows_json: json!(profiled.data_rows),
                                plain_text: profiled.plain_text,
                                period_months: profiled.period_months,
                                topic_tags: profiled.topic_tags,
                                row_count: profiled.data_rows.len() as i32,
                            });
                            b_idx += 1;
                        }
                    }
                }
            }
            let slide_plain = slide_lines.join("\n");
            if !slide_plain.is_empty() {
                all_text.push('\n');
                all_text.push_str(&slide_plain);
                let months = extract_period_months(&slide_plain);
                let topics = classify_topics(&slide_plain);
                blocks.push(CollectedBlock {
                    block_index: b_idx,
                    block_kind: "ppt_slide".to_string(),
                    block_title: format!("슬라이드 {}", s_idx + 1),
                    location_label: format!("Slide {}", s_idx + 1),
                    headers_json: json!([]),
                    rows_json: json!([]),
                    plain_text: slide_plain,
                    period_months: months,
                    topic_tags: topics,
                    row_count: 0,
                });
                b_idx += 1;
            }
        }
    }

    let months = extract_period_months(&all_text);
    let (pmin, pmax) = period_bounds(&months);
    let topics = classify_topics(&all_text);
    let sens = scan_text_sensitive(&all_text);

    CollectedAsset {
        source_system: "google_slides".to_string(),
        external_id: pres_id.to_string(),
        external_url: url,
        folder_trail: "Google Drive".to_string(),
        title,
        summary: format!("Google Slides {}블록(슬라이드/표) 추출", blocks.len()),
        doc_genre: "slide_report".to_string(),
        work_status: "active".to_string(),
        period_min: pmin,
        period_max: pmax,
        covered_months: months,
        topic_tags: topics,
        sheet_or_tab_names: Vec::new(),
        columns,
        blocks,
        discovered_looker_urls: extract_looker_studio_urls(&all_text),
        discovered_google_refs: extract_google_workspace_urls(&all_text)
            .into_iter()
            .map(|(k, id)| (k.to_string(), id))
            .collect(),
        discovered_bq_sources: Vec::new(),
        sensitivity_flags: json!(sens),
    }
}

pub async fn fetch_google_presentation(
    access_token: &str,
    pres_id: &str,
) -> Result<CollectedAsset, String> {
    let clean_id: String = pres_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        .collect();
    let url = format!("https://slides.googleapis.com/v1/presentations/{clean_id}");
    let (status, body) =
        atlas_https_json(reqwest::Method::GET, &url, bearer_headers(access_token)?, None).await?;
    if status != 200 {
        return Err(format!("Google Slides 조회 실패 (HTTP {status})"));
    }
    Ok(parse_google_presentation_to_asset(&clean_id, &body))
}

fn extract_docs_paragraph_text(para: &Value) -> String {
    let mut out = String::new();
    if let Some(elems) = para.get("elements").and_then(|v| v.as_array()) {
        for el in elems {
            if let Some(txt) = el
                .get("textRun")
                .and_then(|t| t.get("content"))
                .and_then(|v| v.as_str())
            {
                out.push_str(txt);
            }
        }
    }
    out.trim().to_string()
}

pub fn parse_google_document_to_asset(doc_id: &str, doc_json: &Value) -> CollectedAsset {
    let title = doc_json
        .get("title")
        .and_then(|v| v.as_str())
        .unwrap_or(doc_id)
        .to_string();
    let url = format!("https://docs.google.com/document/d/{doc_id}");
    let mut blocks = Vec::new();
    let mut columns = Vec::new();
    let mut all_text = title.clone();
    let mut section_title = "문서 본문".to_string();
    let mut section_lines: Vec<String> = Vec::new();
    let mut b_idx = 0i32;

    let flush_section = |sec_title: &str,
                         lines: &mut Vec<String>,
                         blocks: &mut Vec<CollectedBlock>,
                         idx: &mut i32| {
        if lines.is_empty() {
            return;
        }
        let plain = lines.join("\n");
        lines.clear();
        let months = extract_period_months(&plain);
        let topics = classify_topics(&plain);
        blocks.push(CollectedBlock {
            block_index: *idx,
            block_kind: "doc_section".to_string(),
            block_title: sec_title.to_string(),
            location_label: sec_title.to_string(),
            headers_json: json!([]),
            rows_json: json!([]),
            plain_text: plain,
            period_months: months,
            topic_tags: topics,
            row_count: 0,
        });
        *idx += 1;
    };

    if let Some(content) = doc_json
        .get("body")
        .and_then(|b| b.get("content"))
        .and_then(|v| v.as_array())
    {
        for item in content {
            if let Some(para) = item.get("paragraph") {
                let txt = extract_docs_paragraph_text(para);
                if txt.is_empty() {
                    continue;
                }
                let style = para
                    .get("paragraphStyle")
                    .and_then(|s| s.get("namedStyleType"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                if style.starts_with("HEADING_") {
                    flush_section(&section_title, &mut section_lines, &mut blocks, &mut b_idx);
                    section_title = txt.clone();
                } else {
                    section_lines.push(txt.clone());
                }
                all_text.push('\n');
                all_text.push_str(&txt);
            } else if let Some(table) = item.get("table") {
                let mut raw_rows = Vec::new();
                if let Some(trows) = table.get("tableRows").and_then(|v| v.as_array()) {
                    for tr in trows {
                        let mut cells_txt = Vec::new();
                        if let Some(tcells) = tr.get("tableCells").and_then(|v| v.as_array()) {
                            for tc in tcells {
                                let mut cell_parts = Vec::new();
                                if let Some(cc) = tc.get("content").and_then(|v| v.as_array()) {
                                    for sub in cc {
                                        if let Some(p) = sub.get("paragraph") {
                                            let t = extract_docs_paragraph_text(p);
                                            if !t.is_empty() {
                                                cell_parts.push(t);
                                            }
                                        }
                                    }
                                }
                                cells_txt.push(cell_parts.join(" "));
                            }
                        }
                        raw_rows.push(cells_txt);
                    }
                }
                if !raw_rows.is_empty() {
                    let profiled = profile_2d_table(&section_title, &raw_rows);
                    all_text.push('\n');
                    all_text.push_str(&profiled.plain_text);
                    columns.extend(profiled.columns);
                    blocks.push(CollectedBlock {
                        block_index: b_idx,
                        block_kind: "doc_table".to_string(),
                        block_title: format!("{section_title} 표"),
                        location_label: section_title.clone(),
                        headers_json: json!(profiled.headers),
                        rows_json: json!(profiled.data_rows),
                        plain_text: profiled.plain_text,
                        period_months: profiled.period_months,
                        topic_tags: profiled.topic_tags,
                        row_count: profiled.data_rows.len() as i32,
                    });
                    b_idx += 1;
                }
            }
        }
    }
    flush_section(&section_title, &mut section_lines, &mut blocks, &mut b_idx);

    let months = extract_period_months(&all_text);
    let (pmin, pmax) = period_bounds(&months);
    let topics = classify_topics(&all_text);
    let sens = scan_text_sensitive(&all_text);

    CollectedAsset {
        source_system: "google_docs".to_string(),
        external_id: doc_id.to_string(),
        external_url: url,
        folder_trail: "Google Drive".to_string(),
        title,
        summary: format!("Google Docs {}블록 추출", blocks.len()),
        doc_genre: "policy_sop".to_string(),
        work_status: "active".to_string(),
        period_min: pmin,
        period_max: pmax,
        covered_months: months,
        topic_tags: topics,
        sheet_or_tab_names: Vec::new(),
        columns,
        blocks,
        discovered_looker_urls: extract_looker_studio_urls(&all_text),
        discovered_google_refs: extract_google_workspace_urls(&all_text)
            .into_iter()
            .map(|(k, id)| (k.to_string(), id))
            .collect(),
        discovered_bq_sources: Vec::new(),
        sensitivity_flags: json!(sens),
    }
}

pub async fn fetch_google_document(
    access_token: &str,
    doc_id: &str,
) -> Result<CollectedAsset, String> {
    let clean_id: String = doc_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        .collect();
    let url = format!("https://docs.googleapis.com/v1/documents/{clean_id}");
    let (status, body) =
        atlas_https_json(reqwest::Method::GET, &url, bearer_headers(access_token)?, None).await?;
    if status != 200 {
        return Err(format!("Google Docs 조회 실패 (HTTP {status})"));
    }
    Ok(parse_google_document_to_asset(&clean_id, &body))
}

// --- 4. BigQuery Processed Data (Schema + DryRun-capped Result Snapshot) ---

pub fn is_readonly_bq_select(sql: &str) -> bool {
    let trimmed = sql.trim();
    if trimmed.is_empty() || trimmed.len() > 32_768 {
        return false;
    }
    let up = trimmed.to_ascii_uppercase();
    if !(up.starts_with("SELECT") || up.starts_with("WITH")) {
        return false;
    }
    for banned in [
        "INSERT ", "UPDATE ", "DELETE ", "MERGE ", "DROP ", "ALTER ", "CREATE ", "TRUNCATE ",
        "GRANT ", "REVOKE ", "CALL ", "EXECUTE ",
    ] {
        if up.contains(banned) {
            return false;
        }
    }
    true
}

pub fn parse_bigquery_query_result_to_asset(
    project_id: &str,
    external_id: &str,
    title: &str,
    source_system: &str,
    view_sql_opt: Option<&str>,
    query_resp: &Value,
) -> CollectedAsset {
    let mut headers = Vec::new();
    if let Some(fields) = query_resp
        .get("schema")
        .and_then(|s| s.get("fields"))
        .and_then(|v| v.as_array())
    {
        for f in fields {
            if let Some(name) = f.get("name").and_then(|v| v.as_str()) {
                headers.push(name.to_string());
            }
        }
    }
    let mut matrix = Vec::new();
    if !headers.is_empty() {
        matrix.push(headers.clone());
        if let Some(rows) = query_resp.get("rows").and_then(|v| v.as_array()) {
            for r in rows {
                let mut vals = Vec::with_capacity(headers.len());
                if let Some(cells) = r.get("f").and_then(|v| v.as_array()) {
                    for cell in cells {
                        let s = match cell.get("v") {
                            Some(Value::String(st)) => st.clone(),
                            Some(Value::Number(n)) => n.to_string(),
                            Some(Value::Bool(b)) => b.to_string(),
                            _ => String::new(),
                        };
                        vals.push(s);
                    }
                }
                matrix.push(vals);
            }
        }
    }
    let profiled = profile_2d_table(title, &matrix);
    let combined = format!("{title}\n{}\n{}", view_sql_opt.unwrap_or(""), profiled.plain_text);
    let months = extract_period_months(&combined);
    let (pmin, pmax) = period_bounds(&months);
    let topics = classify_topics(&combined);
    let bq_sources = view_sql_opt
        .map(|s| extract_bigquery_sql_sources(s, project_id))
        .unwrap_or_default();

    CollectedAsset {
        source_system: source_system.to_string(),
        external_id: external_id.to_string(),
        external_url: format!("https://console.cloud.google.com/bigquery?project={project_id}"),
        folder_trail: format!("BigQuery / {project_id}"),
        title: title.to_string(),
        summary: format!("BigQuery 가공 결과 {}행 스냅샷", profiled.data_rows.len()),
        doc_genre: "kpi_mart".to_string(),
        work_status: "recurring".to_string(),
        period_min: pmin,
        period_max: pmax,
        covered_months: months.clone(),
        topic_tags: topics.clone(),
        sheet_or_tab_names: vec![external_id.to_string()],
        columns: profiled.columns,
        blocks: vec![CollectedBlock {
            block_index: 0,
            block_kind: "bq_result_table".to_string(),
            block_title: title.to_string(),
            location_label: format!("{external_id} ({}행)", profiled.data_rows.len()),
            headers_json: json!(profiled.headers),
            rows_json: json!(profiled.data_rows),
            plain_text: profiled.plain_text,
            period_months: months,
            topic_tags: topics,
            row_count: profiled.data_rows.len() as i32,
        }],
        discovered_looker_urls: Vec::new(),
        discovered_google_refs: Vec::new(),
        discovered_bq_sources: bq_sources,
        sensitivity_flags: json!(profiled.sensitivity_flags),
    }
}

pub async fn fetch_bigquery_processed_assets(
    access_token: &str,
    project_id: &str,
    dataset_filter: &[String],
    saved_queries: &[(String, String)],
    max_scan_bytes: i64,
) -> Result<Vec<CollectedAsset>, String> {
    let h = bearer_headers(access_token)?;
    let mut out = Vec::new();
    let ds_url = format!(
        "https://bigquery.googleapis.com/bigquery/v2/projects/{}/datasets?maxResults=50",
        pct_encode(project_id)
    );
    let (ds_status, ds_body) =
        atlas_https_json(reqwest::Method::GET, &ds_url, h.clone(), None).await?;
    if ds_status != 200 {
        return Err(format!("BigQuery 데이터셋 조회 실패 (HTTP {ds_status})"));
    }

    if let Some(datasets) = ds_body.get("datasets").and_then(|v| v.as_array()) {
        for ds in datasets {
            let ds_id = ds
                .get("datasetReference")
                .and_then(|r| r.get("datasetId"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            if ds_id.is_empty()
                || (!dataset_filter.is_empty() && !dataset_filter.iter().any(|f| f == ds_id))
            {
                continue;
            }
            let tbl_url = format!(
                "https://bigquery.googleapis.com/bigquery/v2/projects/{}/datasets/{}/tables?maxResults=50",
                pct_encode(project_id),
                pct_encode(ds_id)
            );
            let (ts, tbody) =
                atlas_https_json(reqwest::Method::GET, &tbl_url, h.clone(), None).await?;
            if ts != 200 {
                continue;
            }
            if let Some(tables) = tbody.get("tables").and_then(|v| v.as_array()) {
                for t in tables.iter().take(25) {
                    let t_id = t
                        .get("tableReference")
                        .and_then(|r| r.get("tableId"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    let t_type = t.get("type").and_then(|v| v.as_str()).unwrap_or("TABLE");
                    if t_id.is_empty() {
                        continue;
                    }
                    let meta_url = format!(
                        "https://bigquery.googleapis.com/bigquery/v2/projects/{}/datasets/{}/tables/{}",
                        pct_encode(project_id),
                        pct_encode(ds_id),
                        pct_encode(t_id)
                    );
                    let (ms, tmeta) =
                        atlas_https_json(reqwest::Method::GET, &meta_url, h.clone(), None).await?;
                    if ms != 200 {
                        continue;
                    }
                    let view_sql = tmeta
                        .get("view")
                        .and_then(|v| v.get("query"))
                        .and_then(|v| v.as_str());
                    let data_url = format!(
                        "https://bigquery.googleapis.com/bigquery/v2/projects/{}/datasets/{}/tables/{}/data?maxResults=300",
                        pct_encode(project_id),
                        pct_encode(ds_id),
                        pct_encode(t_id)
                    );
                    let (rows_s, rows_body) = if t_type == "TABLE" {
                        atlas_https_json(reqwest::Method::GET, &data_url, h.clone(), None)
                            .await
                            .unwrap_or((0, json!({})))
                    } else {
                        (0, json!({}))
                    };
                    let mut combined_resp = if rows_s == 200 { rows_body } else { json!({}) };
                    if combined_resp.get("schema").is_none() {
                        combined_resp["schema"] = tmeta.get("schema").cloned().unwrap_or_else(|| json!({}));
                    }
                    let src_sys = if t_type == "VIEW" || t_type == "MATERIALIZED_VIEW" {
                        "bigquery_view"
                    } else {
                        "bigquery_table"
                    };
                    out.push(parse_bigquery_query_result_to_asset(
                        project_id,
                        &format!("{project_id}.{ds_id}.{t_id}"),
                        &format!("{ds_id}.{t_id}"),
                        src_sys,
                        view_sql,
                        &combined_resp,
                    ));
                }
            }
        }
    }

    let q_url = format!(
        "https://bigquery.googleapis.com/bigquery/v2/projects/{}/queries",
        pct_encode(project_id)
    );
    for (q_title, q_sql) in saved_queries {
        if !is_readonly_bq_select(q_sql) {
            continue;
        }
        let dry_req = json!({
            "query": q_sql,
            "useLegacySql": false,
            "dryRun": true,
        });
        let (ds, dry_resp) =
            atlas_https_json(reqwest::Method::POST, &q_url, h.clone(), Some(&dry_req)).await?;
        if ds != 200 {
            continue;
        }
        let bytes_est = dry_resp
            .get("totalBytesProcessed")
            .and_then(|v| v.as_str())
            .and_then(|s| s.parse::<i64>().ok())
            .unwrap_or(0);
        if bytes_est > max_scan_bytes {
            return Err(format!(
                "BigQuery 쿼리 '{}' 예상 스캔량({bytes_est}B)이 상한({max_scan_bytes}B)을 초과했습니다",
                q_title
            ));
        }
        let run_req = json!({
            "query": q_sql,
            "useLegacySql": false,
            "maxResults": 1000,
        });
        let (rs, run_resp) =
            atlas_https_json(reqwest::Method::POST, &q_url, h.clone(), Some(&run_req)).await?;
        if rs == 200 {
            out.push(parse_bigquery_query_result_to_asset(
                project_id,
                &format!("query:{project_id}:{q_title}"),
                q_title,
                "bigquery_query",
                Some(q_sql),
                &run_resp,
            ));
        }
    }

    Ok(out)
}

// --- 5. Free Looker Studio PDF/CSV Snapshot Parser ---

pub fn parse_csv_rows(text: &str) -> Vec<Vec<String>> {
    let trimmed = text.trim_start_matches('\u{feff}');
    let mut rows = Vec::new();
    let mut current_row = Vec::new();
    let mut field = String::new();
    let mut in_quotes = false;
    let mut chars = trimmed.chars().peekable();

    while let Some(ch) = chars.next() {
        if in_quotes {
            if ch == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    field.push('"');
                } else {
                    in_quotes = false;
                }
            } else {
                field.push(ch);
            }
        } else {
            match ch {
                '"' => in_quotes = true,
                ',' | '\t' => {
                    current_row.push(field.trim().to_string());
                    field.clear();
                }
                '\n' => {
                    current_row.push(field.trim().to_string());
                    field.clear();
                    if current_row.iter().any(|c| !c.is_empty()) {
                        rows.push(current_row);
                    }
                    current_row = Vec::new();
                }
                '\r' => {}
                _ => field.push(ch),
            }
        }
    }
    if !field.is_empty() || !current_row.is_empty() {
        current_row.push(field.trim().to_string());
        if current_row.iter().any(|c| !c.is_empty()) {
            rows.push(current_row);
        }
    }
    rows
}

pub async fn parse_looker_snapshot_bytes(
    filename: &str,
    bytes: &[u8],
) -> Result<(Vec<CollectedBlock>, Vec<ProfiledColumn>, Vec<String>, Vec<String>), String> {
    let ext = filename
        .rsplit('.')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    if ext == "csv" || ext == "tsv" {
        let text = String::from_utf8_lossy(bytes).to_string();
        let matrix = parse_csv_rows(&text);
        let profiled = profile_2d_table(filename, &matrix);
        let block = CollectedBlock {
            block_index: 0,
            block_kind: "looker_snapshot".to_string(),
            block_title: filename.to_string(),
            location_label: format!("Looker CSV ({}행)", profiled.data_rows.len()),
            headers_json: json!(profiled.headers),
            rows_json: json!(profiled.data_rows),
            plain_text: profiled.plain_text,
            period_months: profiled.period_months.clone(),
            topic_tags: profiled.topic_tags.clone(),
            row_count: profiled.data_rows.len() as i32,
        };
        return Ok((
            vec![block],
            profiled.columns,
            profiled.period_months,
            profiled.topic_tags,
        ));
    }

    if ext == "pdf" {
        let pdf_bytes = bytes.to_vec();
        let fname = filename.to_string();
        let text = tokio::task::spawn_blocking(move || -> Result<String, String> {
            let tmp_path = std::env::temp_dir().join(format!("moa_looker_{}.pdf", Uuid::new_v4()));
            std::fs::write(&tmp_path, &pdf_bytes)
                .map_err(|e| format!("임시 PDF 쓰기 실패: {e}"))?;
            let output = Command::new("/usr/bin/pdftotext")
                .args(["-layout", "-nopgbrk"])
                .arg(&tmp_path)
                .arg("-")
                .stdin(Stdio::null())
                .output();
            let _ = std::fs::remove_file(&tmp_path);
            let out = output.map_err(|e| format!("pdftotext 실행 실패: {e}"))?;
            if !out.status.success() {
                return Err("PDF 텍스트 추출 실패".to_string());
            }
            Ok(String::from_utf8_lossy(&out.stdout).to_string())
        })
        .await
        .map_err(|_| "PDF 처리 작업 중단".to_string())??;

        let months = extract_period_months(&text);
        let topics = classify_topics(&text);
        let block = CollectedBlock {
            block_index: 0,
            block_kind: "looker_snapshot".to_string(),
            block_title: fname,
            location_label: "Looker Studio PDF 스냅샷".to_string(),
            headers_json: json!([]),
            rows_json: json!([]),
            plain_text: text,
            period_months: months.clone(),
            topic_tags: topics.clone(),
            row_count: 0,
        };
        return Ok((vec![block], Vec::new(), months, topics));
    }

    Err("Looker Studio 스냅샷은 .csv, .tsv, .pdf 파일만 지원합니다".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_notion_db_and_google_sheets_and_slides_and_bq() {
        let db_obj = json!({
            "id": "db-1",
            "url": "https://www.notion.so/db1",
            "title": [{"plain_text": "2025~2026 기공료 관리 DB"}],
            "properties": { "월": {}, "금액": {}, "상태": {} }
        });
        let db_rows = json!({
            "results": [{
                "properties": {
                    "월": { "type": "rich_text", "rich_text": [{"plain_text": "2025-08"}] },
                    "금액": { "type": "number", "number": 4500000 },
                    "상태": { "type": "status", "status": { "name": "확정" } }
                }
            }]
        });
        let n_asset = parse_notion_database_query_to_asset(&db_obj, &db_rows);
        assert_eq!(n_asset.source_system, "notion_db");
        assert!(n_asset.covered_months.contains(&"2025-08".to_string()));
        assert!(n_asset.topic_tags.contains(&"lab_fee".to_string()));

        let gs_meta = json!({ "properties": { "title": "강남본원 기공료 원장" } });
        let gs_batch = json!({
            "valueRanges": [{
                "range": "'2025년'!A1:B3",
                "values": [["월", "기공료(원)"], ["2025-03", "1100000"], ["2025-04", "1200000"]]
            }]
        });
        let gs_asset = parse_google_sheets_batch_to_asset("sheet123", &gs_meta, &gs_batch);
        assert_eq!(gs_asset.blocks.len(), 1);
        assert_eq!(gs_asset.blocks[0].row_count, 2);

        let bq_resp = json!({
            "schema": { "fields": [{ "name": "ym" }, { "name": "lab_fee" }] },
            "rows": [{ "f": [{ "v": "2026-01" }, { "v": "9800000" }] }]
        });
        let bq_asset = parse_bigquery_query_result_to_asset(
            "dental-prod",
            "dental-prod.mart.lab_fee_2026",
            "2026년 기공료 가공 뷰",
            "bigquery_view",
            Some("SELECT ym, lab_fee FROM `dental-prod.raw.sheets_lab`"),
            &bq_resp,
        );
        assert_eq!(bq_asset.discovered_bq_sources, vec!["dental-prod.raw.sheets_lab"]);
        assert!(bq_asset.covered_months.contains(&"2026-01".to_string()));
    }

    #[test]
    fn enforces_readonly_bq_select_and_csv_parser() {
        assert!(is_readonly_bq_select("WITH a AS (SELECT 1) SELECT * FROM a"));
        assert!(!is_readonly_bq_select("DELETE FROM prod.table WHERE 1=1"));
        let rows = parse_csv_rows("\u{feff}월,기공료\n2025-05,\"1,200,000\"\n");
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1][1], "1,200,000");
    }

    #[test]
    fn builds_notion_oauth_url_and_validates_redirect_uri() {
        let u = build_notion_oauth_authorize_url(
            "438d872b-594c-8154-9e47-003705a06cb3",
            "https://moa.qaredi.com/atlas/oauth/notion/callback",
            "st_abc123",
        );
        assert!(u.starts_with("https://api.notion.com/v1/oauth/authorize?"));
        assert!(u.contains("client_id=438d872b-594c-8154-9e47-003705a06cb3"));
        assert!(u.contains("owner=user"));
        assert!(u.contains("response_type=code"));
        assert!(u.contains("state=st_abc123"));
        assert!(validate_oauth_redirect_uri("https://moa.qaredi.com/atlas/oauth/notion/callback").is_ok());
        assert!(validate_oauth_redirect_uri("http://localhost:8080/atlas/oauth/notion/callback").is_ok());
        assert!(validate_oauth_redirect_uri("http://evil.example.com/cb").is_err());
        assert!(validate_oauth_redirect_uri("https://moa.qaredi.com/cb#frag").is_err());
        assert!(validate_oauth_redirect_uri("javascript:alert(1)").is_err());
    }
}

#![forbid(unsafe_code)]

use std::collections::{BTreeMap, BTreeSet};
use std::net::SocketAddr;
use std::time::Duration;

use reqwest::header::{HeaderValue, CONTENT_TYPE, USER_AGENT};
use reqwest::redirect::Policy;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::atlas_profiler::{classify_topics, extract_period_months, CANONICAL_TOPICS};
use crate::fetch_guard::{parse_target, resolve_public_ip};
use crate::gemini::valid_gemini_key;

const GEMINI_HOST: &str = "generativelanguage.googleapis.com";
const ATLAS_RAG_UA: &str = "moa-atlas-rag/1";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RagQueryIntent {
    pub raw_query: String,
    pub target_topic: Option<String>,
    pub target_label: String,
    pub period_start: String,
    pub period_end: String,
    pub expected_months: Vec<String>,
    pub keywords: Vec<String>,
    pub wants_aggregation: bool,
    #[serde(default)]
    pub query_mode: String,
    #[serde(default)]
    pub schedule_anchor_date: String,
    #[serde(default)]
    pub inferred_dept: String,
    #[serde(default)]
    pub cross_dept_overview: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct PredecessorLink {
    pub asset_public_id: String,
    pub title: String,
    pub due_raw: String,
    pub due_end: String,
    pub status: String,
    pub relation_note: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct WorkstreamChain {
    pub stream_id: String,
    pub stream_name: String,
    pub owner_hint: String,
    pub pre_count: usize,
    pub completed_pre_count: usize,
    pub post_count: usize,
    pub first_week_count: usize,
    pub pending_decision_count: usize,
    pub pre_summary: String,
    pub post_summary: String,
    pub dependency_note: String,
    pub pre_milestones: Vec<PredecessorLink>,
    #[serde(default)]
    pub functional_dept: String,
    #[serde(default)]
    pub span_start: String,
    #[serde(default)]
    pub span_end: String,
    #[serde(default)]
    pub avg_importance: u8,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct DeptDomainCard {
    pub domain_code: String,
    pub domain_name: String,
    pub filter_category: String,
    pub status_badge: String,
    pub asset_count: usize,
    pub active_count: usize,
    pub urgent_count: usize,
    pub current_focus: String,
    pub recent_or_past: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct AiCuratedDashboardSpec {
    pub headline: String,
    pub executive_summary: String,
    pub key_takeaways: Vec<String>,
    pub dept_domains: Vec<DeptDomainCard>,
    pub workstreams: Vec<WorkstreamChain>,
    pub heatmap_rows: Vec<String>,
    pub heatmap_cols: Vec<String>,
    pub heatmap_matrix: Vec<Vec<usize>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ScheduleTaskItem {
    pub citation_no: usize,
    pub asset_public_id: String,
    pub title: String,
    pub category: String,
    pub status: String,
    pub due_raw: String,
    pub due_start: String,
    pub due_end: String,
    pub priority: String,
    pub action_items: Vec<String>,
    pub summary_line: String,
    pub dept_code: String,
    pub source_system: String,
    #[serde(default)]
    pub assignee: String,
    #[serde(default)]
    pub period_bucket: String,
    #[serde(default)]
    pub is_urgent: bool,
    #[serde(default)]
    pub predecessor_links: Vec<PredecessorLink>,
    #[serde(default)]
    pub functional_dept: String,
    #[serde(default)]
    pub speed_score: u8,
    #[serde(default)]
    pub accuracy_score: u8,
    #[serde(default)]
    pub importance_score: u8,
    #[serde(default)]
    pub quadrant: String,
    #[serde(default)]
    pub matrix_rationale: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ScheduleBriefing {
    pub anchor_date: String,
    pub upcoming_tasks: Vec<ScheduleTaskItem>,
    pub first_week_count: usize,
    pub pending_decisions: Vec<ScheduleTaskItem>,
    pub handover_docs: Vec<ScheduleTaskItem>,
    pub bucket_counts: Vec<(String, usize)>,
    #[serde(default)]
    pub prior_tasks: Vec<ScheduleTaskItem>,
    #[serde(default)]
    pub workstreams: Vec<WorkstreamChain>,
}

#[derive(Debug, Clone)]
pub struct RagCandidateBlock {
    pub block_id: i64,
    pub asset_id: i64,
    pub asset_public_id: String,
    pub source_system: String,
    pub asset_title: String,
    pub dept_code: String,
    pub folder_trail: String,
    pub external_url: String,
    pub is_reference_archive: bool,
    pub block_index: i32,
    pub block_kind: String,
    pub block_title: String,
    pub location_label: String,
    pub headers: Vec<String>,
    pub rows: Vec<Vec<String>>,
    pub plain_text: String,
    pub period_months: Vec<String>,
    pub topic_tags: Vec<String>,
    pub embedding: Option<Vec<f32>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RankedEvidence {
    pub citation_no: usize,
    pub block_id: i64,
    pub asset_public_id: String,
    pub source_system: String,
    pub asset_title: String,
    pub dept_code: String,
    pub folder_trail: String,
    pub external_url: String,
    pub is_reference_archive: bool,
    pub block_index: i32,
    pub block_kind: String,
    pub block_title: String,
    pub location_label: String,
    pub headers: Vec<String>,
    pub rows: Vec<Vec<String>>,
    pub snippet: String,
    #[serde(skip, default)]
    pub full_text: String,
    pub period_months: Vec<String>,
    pub topic_tags: Vec<String>,
    pub rrf_score: f64,
    pub vec_sim: Option<f32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AlignedRow {
    pub month: String,
    pub entity_or_item: String,
    pub raw_value: String,
    pub unit_label: String,
    pub amount_krw: i64,
    pub citation_no: usize,
    pub asset_title: String,
    pub location_label: String,
    pub source_system: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MonthlyRollup {
    pub month: String,
    pub total_krw: i64,
    pub row_count: usize,
    pub sources: Vec<String>,
    pub citation_nos: Vec<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AnnualRollup {
    pub year: String,
    pub total_krw: i64,
    pub covered_months_count: usize,
    pub row_count: usize,
    pub yoy_growth_pct: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SourceRollup {
    pub source_system: String,
    pub total_krw: i64,
    pub row_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MergedAggregation {
    pub metric_label: String,
    pub grand_total_krw: i64,
    pub total_aligned_rows: usize,
    pub annual_rollups: Vec<AnnualRollup>,
    pub monthly_rollups: Vec<MonthlyRollup>,
    pub source_rollups: Vec<SourceRollup>,
    pub missing_months: Vec<String>,
    pub overlap_warnings: Vec<String>,
    pub aligned_rows: Vec<AlignedRow>,
}

pub fn l2_normalize_vec(v: &[f32]) -> Vec<f32> {
    let norm_sq: f32 = v.iter().map(|x| x * x).sum();
    if norm_sq <= 1e-12 {
        return v.to_vec();
    }
    let inv = 1.0 / norm_sq.sqrt();
    v.iter().map(|x| x * inv).collect()
}

pub fn cosine_similarity(a: &[f32], b: &[f32]) -> f32 {
    if a.is_empty() || a.len() != b.len() {
        return 0.0;
    }
    a.iter().zip(b.iter()).map(|(x, y)| x * y).sum()
}

pub fn redact_sensitive_for_llm(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0usize;
    while i < chars.len() {
        if chars[i].is_ascii_digit() {
            let mut j = i;
            let mut digits = 0usize;
            while j < chars.len() && (chars[j].is_ascii_digit() || chars[j] == '-') {
                if chars[j].is_ascii_digit() {
                    digits += 1;
                }
                j += 1;
            }
            if digits >= 13 && digits <= 19 {
                out.push_str("[민감번호 마스킹]");
                i = j;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

async fn gemini_post_json(api_key: &str, url: &str, payload: &Value) -> Result<(u16, Value), String> {
    if !valid_gemini_key(api_key) {
        return Err("올바르지 않은 Gemini API 키 형식입니다".to_string());
    }
    let (host, rebuilt) = parse_target(url).map_err(|e| format!("URL 오류: {}", e.reason))?;
    if host != GEMINI_HOST {
        return Err("허용되지 않은 Gemini 호스트입니다".to_string());
    }
    let ip = resolve_public_ip(&host)
        .await
        .map_err(|e| format!("Gemini DNS/IP 검증 실패: {}", e.reason))?;
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(Policy::none())
        .https_only(true)
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(45))
        .resolve(&host, SocketAddr::new(ip, 443))
        .build()
        .map_err(|_| "HTTP 클라이언트 생성 실패".to_string())?;

    let key_hv = HeaderValue::from_str(api_key.trim())
        .map_err(|_| "API 키 헤더 생성 실패".to_string())?;
    let mut resp = client
        .post(&rebuilt)
        .header(USER_AGENT, ATLAS_RAG_UA)
        .header(CONTENT_TYPE, "application/json")
        .header("x-goog-api-key", key_hv)
        .body(payload.to_string())
        .send()
        .await
        .map_err(|e| format!("Gemini 요청 실패: {e}"))?;

    let status = resp.status().as_u16();
    let mut buf = Vec::new();
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|_| "Gemini 응답 수신 실패".to_string())?
    {
        if buf.len() + chunk.len() > 2 * 1024 * 1024 {
            return Err("Gemini 응답 크기 초과".to_string());
        }
        buf.extend_from_slice(&chunk);
    }
    let val: Value = serde_json::from_slice(&buf).unwrap_or_else(|_| json!({}));
    Ok((status, val))
}

pub async fn gemini_embed_batch(
    api_key: &str,
    texts: &[String],
) -> Result<(String, Vec<Vec<f32>>), String> {
    if texts.is_empty() {
        return Ok(("gemini-embedding-001".to_string(), Vec::new()));
    }
    for model in ["gemini-embedding-001", "gemini-embedding-2", "text-embedding-004"] {
        let url = format!(
            "https://generativelanguage.googleapis.com/v1beta/models/{model}:batchEmbedContents"
        );
        let requests: Vec<Value> = texts
            .iter()
            .map(|t| {
                let mut req = json!({
                    "model": format!("models/{model}"),
                    "content": { "parts": [{ "text": redact_sensitive_for_llm(t).chars().take(4000).collect::<String>() }] }
                });
                if model.starts_with("gemini-embedding") {
                    req["outputDimensionality"] = json!(768);
                }
                req
            })
            .collect();
        let (status, resp) = gemini_post_json(api_key, &url, &json!({ "requests": requests })).await?;
        if matches!(status, 404 | 400) {
            continue;
        }
        if status != 200 {
            return Err(format!("Gemini Embedding 오류 (HTTP {status})"));
        }
        let embs = resp
            .get("embeddings")
            .and_then(|v| v.as_array())
            .ok_or_else(|| "Gemini 임베딩 응답 형식 오류".to_string())?;
        let mut out = Vec::with_capacity(embs.len());
        for e in embs {
            let vals: Vec<f32> = e
                .get("values")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|x| x.as_f64().map(|f| f as f32))
                        .collect()
                })
                .unwrap_or_default();
            out.push(l2_normalize_vec(&vals));
        }
        return Ok((model.to_string(), out));
    }
    Err("사용 가능한 Gemini Embedding 모델을 찾지 못했습니다".to_string())
}

pub async fn gemini_test_api_key(api_key: &str) -> Result<String, String> {
    let (model, vecs) =
        gemini_embed_batch(api_key, &["MOA 데이터 지도 연결 테스트".to_string()]).await?;
    let dims = vecs.first().map(|v| v.len()).unwrap_or(0);
    Ok(format!("Gemini 연결 확인 (모델: {model}, {dims}차원)"))
}

pub fn extract_embedded_gemini_key(raw: &str) -> Option<String> {
    let bytes = raw.as_bytes();
    let mut i = 0usize;
    while i + 39 <= bytes.len() {
        if &bytes[i..i + 4] == b"AIza" {
            let mut end = i + 4;
            while end < bytes.len()
                && (bytes[end].is_ascii_alphanumeric() || matches!(bytes[end], b'_' | b'-'))
            {
                end += 1;
            }
            let len = end - i;
            if (35..=56).contains(&len) {
                let cand = &raw[i..end];
                if valid_gemini_key(cand) {
                    return Some(cand.to_string());
                }
            }
            i = end;
        } else {
            i += 1;
        }
    }
    None
}

const GEMINI_SYNTH_MODELS: &[&str] = &[
    "gemini-helium",
    "gemini-4-carbon",
    "gemini-3.8-flash",
    "gemini-3.6-flash",
    "gemini-3.5-flash",
];

fn extract_candidate_text(resp: &Value) -> String {
    resp.get("candidates")
        .and_then(|c| c.as_array())
        .and_then(|a| a.first())
        .and_then(|c| c.get("content"))
        .and_then(|c| c.get("parts"))
        .and_then(|p| p.as_array())
        .map(|parts| {
            parts
                .iter()
                .filter(|p| p.get("thought") != Some(&Value::Bool(true)))
                .filter_map(|p| p.get("text").and_then(|t| t.as_str()))
                .collect::<Vec<_>>()
                .join("")
        })
        .unwrap_or_default()
}

pub async fn gemini_synthesize_grounded_insight(
    api_key: &str,
    system_prompt: &str,
    user_prompt: &str,
) -> Result<(String, String), String> {
    let clean_prompt = redact_sensitive_for_llm(user_prompt);
    for model in GEMINI_SYNTH_MODELS {
        let url = format!(
            "https://generativelanguage.googleapis.com/v1beta/models/{model}:generateContent"
        );
        let payload = json!({
            "systemInstruction": { "parts": [{ "text": system_prompt }] },
            "contents": [{ "role": "user", "parts": [{ "text": clean_prompt }] }],
            "generationConfig": { "maxOutputTokens": 16384, "temperature": 0.2 }
        });
        let (status, resp) = gemini_post_json(api_key, &url, &payload).await?;
        if status == 404 {
            continue;
        }
        if status != 200 {
            return Err(format!("Gemini 생성 오류 (HTTP {status})"));
        }
        let text = extract_candidate_text(&resp);
        if !text.trim().is_empty() {
            return Ok(((*model).to_string(), text.trim().to_string()));
        }
    }
    Err("Gemini 요약 응답을 받지 못했습니다".to_string())
}

pub async fn gemini_synthesize_dashboard_json(
    api_key: &str,
    system_prompt: &str,
    user_prompt: &str,
) -> Result<(String, Value), String> {
    let clean_prompt = redact_sensitive_for_llm(user_prompt);
    for model in GEMINI_SYNTH_MODELS {
        let url = format!(
            "https://generativelanguage.googleapis.com/v1beta/models/{model}:generateContent"
        );
        let payload = json!({
            "systemInstruction": { "parts": [{ "text": system_prompt }] },
            "contents": [{ "role": "user", "parts": [{ "text": clean_prompt }] }],
            "generationConfig": {
                "maxOutputTokens": 16384,
                "temperature": 0.15,
                "responseMimeType": "application/json"
            }
        });
        let (status, resp) = gemini_post_json(api_key, &url, &payload).await?;
        if matches!(status, 404 | 400) {
            continue;
        }
        if status != 200 {
            return Err(format!("Gemini JSON 생성 오류 (HTTP {status})"));
        }
        let raw_text = extract_candidate_text(&resp);
        let trimmed = raw_text.trim();
        let json_str = trimmed
            .strip_prefix("```json")
            .or_else(|| trimmed.strip_prefix("```"))
            .map(str::trim)
            .and_then(|s| s.strip_suffix("```"))
            .map(str::trim)
            .unwrap_or(trimmed);
        if let Ok(parsed) = serde_json::from_str::<Value>(json_str) {
            if parsed.is_object() {
                return Ok(((*model).to_string(), parsed));
            }
        }
    }
    Err("Gemini 구조화 JSON 응답을 받지 못했습니다".to_string())
}

fn expand_month_range(start_ym: &str, end_ym: &str) -> Vec<String> {
    let parse_ym = |s: &str| -> Option<(i32, i32)> {
        let (y, m) = s.trim().split_once('-')?;
        let yi: i32 = y.parse().ok()?;
        let mi: i32 = m.parse().ok()?;
        if (2018..=2030).contains(&yi) && (1..=12).contains(&mi) {
            Some((yi, mi))
        } else {
            None
        }
    };
    let (Some((sy, sm)), Some((ey, em))) = (parse_ym(start_ym), parse_ym(end_ym)) else {
        return Vec::new();
    };
    let mut cur = sy * 12 + (sm - 1);
    let end = ey * 12 + (em - 1);
    if cur > end || (end - cur) > 60 {
        return Vec::new();
    }
    let mut out = Vec::new();
    while cur <= end {
        out.push(format!("{:04}-{:02}", cur / 12, (cur % 12) + 1));
        cur += 1;
    }
    out
}

fn infer_dept_from_query(query: &str) -> String {
    if ["전략기획", "전략 기획", "기획실", "기획팀"]
        .iter()
        .any(|k| query.contains(k))
    {
        "strategy".to_string()
    } else if ["재무", "회계", "세무", "자금"].iter().any(|k| query.contains(k)) {
        "finance".to_string()
    } else if ["마케팅", "홍보"].iter().any(|k| query.contains(k)) {
        "marketing".to_string()
    } else if ["인사", "총무", "노무"].iter().any(|k| query.contains(k)) {
        "hr".to_string()
    } else if ["기공소", "운영지원"].iter().any(|k| query.contains(k)) {
        "ops_support".to_string()
    } else {
        String::new()
    }
}

fn parse_schedule_anchor_date(query: &str) -> String {
    // 1. Explicit YYYY-MM-DD / YYYY/MM/DD
    let bytes = query.as_bytes();
    for i in 0..bytes.len() {
        if i + 8 <= bytes.len() && bytes[i..i + 4].iter().all(u8::is_ascii_digit) {
            if let Ok(yr) = std::str::from_utf8(&bytes[i..i + 4]).unwrap_or("").parse::<u32>() {
                if (2024..=2029).contains(&yr) && matches!(bytes[i + 4], b'-' | b'/' | b'.') {
                    let rest = &query[i + 5..];
                    let mut parts = rest.split(|c: char| !c.is_ascii_digit());
                    if let (Some(ms), Some(ds)) = (parts.next(), parts.next()) {
                        if let (Ok(m), Ok(d)) = (ms.parse::<u32>(), ds.parse::<u32>()) {
                            if (1..=12).contains(&m) && (1..=31).contains(&d) {
                                return format!("{yr:04}-{m:02}-{d:02}");
                            }
                        }
                    }
                }
            }
        }
    }
    // 2. Korean "M월 D일"
    let chars: Vec<char> = query.chars().collect();
    for idx in 0..chars.len() {
        if chars[idx] == '월' && idx > 0 {
            let mut ms = idx;
            while ms > 0 && chars[ms - 1].is_ascii_digit() {
                ms -= 1;
            }
            if ms < idx {
                if let Ok(m) = chars[ms..idx].iter().collect::<String>().parse::<u32>() {
                    if (1..=12).contains(&m) {
                        let mut ds = idx + 1;
                        while ds < chars.len() && chars[ds].is_whitespace() {
                            ds += 1;
                        }
                        let mut de = ds;
                        while de < chars.len() && chars[de].is_ascii_digit() {
                            de += 1;
                        }
                        if de > ds && de < chars.len() && chars[de] == '일' {
                            if let Ok(d) = chars[ds..de].iter().collect::<String>().parse::<u32>() {
                                if (1..=31).contains(&d) {
                                    let yr = if m <= 6 { 2027 } else { 2026 };
                                    return format!("{yr:04}-{m:02}-{d:02}");
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    if query.contains("1월") {
        return "2027-01-01".to_string();
    }
    "2026-12-28".to_string()
}

pub fn parse_atlas_query_intent(
    query: &str,
    explicit_start: Option<&str>,
    explicit_end: Option<&str>,
) -> RagQueryIntent {
    let mut start = explicit_start.unwrap_or("").trim().to_string();
    let mut end = explicit_end.unwrap_or("").trim().to_string();

    if start.is_empty() || end.is_empty() {
        let months = extract_period_months(query);
        if months.len() >= 2 {
            if start.is_empty() {
                start = months[0].clone();
            }
            if end.is_empty() {
                end = months[months.len() - 1].clone();
            }
        } else if query.contains("25~26") || query.contains("2025~2026") || query.contains("'25~'26") || (query.contains("25") && query.contains("26")) {
            start = "2025-01".to_string();
            end = "2026-12".to_string();
        } else if query.contains("24~26") || query.contains("2024~2026") || query.contains("'24~'26") {
            start = "2024-01".to_string();
            end = "2026-12".to_string();
        } else if query.contains("24~25") || query.contains("2024~2025") {
            start = "2024-01".to_string();
            end = "2025-12".to_string();
        } else if query.contains("2026년") || query.contains("26년") {
            start = "2026-01".to_string();
            end = "2026-12".to_string();
        } else if query.contains("2025년") || query.contains("25년") {
            start = "2025-01".to_string();
            end = "2025-12".to_string();
        } else if query.contains("2024년") || query.contains("24년") {
            start = "2024-01".to_string();
            end = "2024-12".to_string();
        }
    }

    let expected_months = if !start.is_empty() && !end.is_empty() {
        expand_month_range(&start, &end)
    } else {
        Vec::new()
    };

    let inferred_dept = infer_dept_from_query(query);
    let cross_dept_overview = query.contains("부서별")
        || query.contains("전사")
        || query.contains("전체 부서")
        || query.contains("부서 현황");
    let schedule_cues = [
        "일정", "스케줄", "출근", "예정", "마감", "기한", "할 일", "할일", "해야 할",
        "진행 중", "인수인계", "업무 내용", "업무내용", "업무 요약", "결정 요청",
        "컨펌 대기", "로드맵", "체크리스트", "우선순위",
    ];
    let numeric_cues = [
        "집계", "합계", "합산", "총액", "추이", "얼마", "정산", "단가",
        "매출", "기공료", "광고비", "인건비", "재료비", "수납", "손익",
    ];
    let has_schedule_cue = schedule_cues.iter().any(|w| query.contains(w));
    let has_numeric_cue = numeric_cues.iter().any(|w| query.contains(w));

    let topics = classify_topics(query);
    let mut target_topic = topics.first().cloned();
    let mut target_label = target_topic
        .as_deref()
        .and_then(|tk| CANONICAL_TOPICS.iter().find(|(k, _)| *k == tk).map(|(_, l)| *l))
        .unwrap_or("통합 검색")
        .to_string();

    let stop_words = ["년", "월", "해줘", "알려줘", "보고", "집계", "찾아줘", "해서", "정리", "요약", "이후", "예정된", "내용"];
    let mut keywords: Vec<String> = query
        .split(|c: char| c.is_whitespace() || matches!(c, ',' | '.' | '?' | '!' | '~' | '/'))
        .map(str::trim)
        .filter(|w| w.chars().count() >= 2 && !stop_words.contains(w))
        .map(str::to_string)
        .collect();
    if let Some(ref tk) = target_topic {
        match tk.as_str() {
            "lab_fee" => {
                for extra in ["기공료", "기공비", "외주기공"] {
                    if !keywords.iter().any(|k| k == extra) {
                        keywords.push(extra.to_string());
                    }
                }
            }
            "revenue" => {
                for extra in ["매출", "수납"] {
                    if !keywords.iter().any(|k| k == extra) {
                        keywords.push(extra.to_string());
                    }
                }
            }
            _ => {}
        }
    }

    let (query_mode, wants_aggregation, schedule_anchor_date) = if has_schedule_cue && !has_numeric_cue {
        if target_topic.is_none() {
            target_topic = Some("handover_sop".to_string());
        }
        target_label = "업무 일정 · 인수인계 브리핑".to_string();
        ("schedule_briefing".to_string(), false, parse_schedule_anchor_date(query))
    } else if has_numeric_cue
        || (target_topic.is_some()
            && target_topic.as_deref() != Some("handover_sop")
            && ["통계", "비교", "현황"].iter().any(|w| query.contains(w)))
    {
        ("metric_aggregation".to_string(), true, String::new())
    } else {
        if target_label == "통합 검색" {
            target_label = "문서 핵심 종합 요약".to_string();
        }
        ("document_synthesis".to_string(), false, String::new())
    };

    RagQueryIntent {
        raw_query: query.to_string(),
        target_topic,
        target_label,
        period_start: start,
        period_end: end,
        expected_months,
        keywords,
        wants_aggregation,
        query_mode,
        schedule_anchor_date,
        inferred_dept,
        cross_dept_overview,
    }
}

pub fn rank_hybrid_rrf(
    candidates: Vec<RagCandidateBlock>,
    intent: &RagQueryIntent,
    query_vec: Option<&[f32]>,
    top_k: usize,
) -> Vec<RankedEvidence> {
    if candidates.is_empty() {
        return Vec::new();
    }
    let n = candidates.len();
    let mut lex_scores: Vec<(usize, f64)> = Vec::with_capacity(n);
    let mut vec_scores: Vec<(usize, f32)> = Vec::new();

    for (idx, c) in candidates.iter().enumerate() {
        let mut lscore = 0.0f64;
        let title_low = c.asset_title.to_ascii_lowercase();
        let blk_low = c.block_title.to_ascii_lowercase();
        let hdr_str = c.headers.join(" ");
        let body_low = c.plain_text.to_ascii_lowercase();

        for kw in &intent.keywords {
            let kl = kw.to_ascii_lowercase();
            if title_low.contains(&kl) {
                lscore += 5.0;
            }
            if blk_low.contains(&kl) || hdr_str.to_ascii_lowercase().contains(&kl) {
                lscore += 4.0;
            }
            if body_low.contains(&kl) {
                lscore += 2.0;
            }
        }
        if let Some(ref tt) = intent.target_topic {
            if c.topic_tags.iter().any(|t| t == tt) {
                lscore += 6.0;
            }
        }
        if !intent.expected_months.is_empty() {
            let overlap = c
                .period_months
                .iter()
                .filter(|m| intent.expected_months.contains(m))
                .count();
            lscore += (overlap.min(12) as f64) * 1.5;
        }
        if intent.wants_aggregation
            && ((!c.headers.is_empty() && !c.rows.is_empty()) || has_markdown_pipe_table(&c.plain_text))
        {
            lscore += 4.5;
        }
        if intent.query_mode == "schedule_briefing" {
            if c.plain_text.contains("**업무 마감일**: 2027-")
                || c.plain_text.contains("**업무 마감일**: 2026-12-2")
                || c.plain_text.contains("**업무 마감일**: 2026-12-3")
            {
                lscore += 12.0;
            }
            if c.asset_title.contains("인수인계")
                || c.asset_title.contains("운영 안정화")
                || c.asset_title.contains("오버뷰")
            {
                lscore += 10.0;
            }
            if c.asset_title.contains("[결정 요청]") || c.plain_text.contains("대표님 컨펌 대기") {
                lscore += 8.0;
            }
        }
        lex_scores.push((idx, lscore));

        if let (Some(qv), Some(bv)) = (query_vec, c.embedding.as_deref()) {
            let sim = cosine_similarity(qv, bv);
            vec_scores.push((idx, sim));
        }
    }

    lex_scores.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    vec_scores.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));

    let mut lex_rank_map = vec![n + 1; n];
    for (rank, (idx, _)) in lex_scores.iter().enumerate() {
        lex_rank_map[*idx] = rank + 1;
    }
    let mut vec_rank_map: Vec<Option<(usize, f32)>> = vec![None; n];
    for (rank, (idx, sim)) in vec_scores.iter().enumerate() {
        vec_rank_map[*idx] = Some((rank + 1, *sim));
    }

    let mut fused: Vec<(usize, f64, Option<f32>)> = (0..n)
        .map(|idx| {
            let lr = lex_rank_map[idx];
            let mut rrf = 1.0 / (60.0 + lr as f64);
            let mut vsim = None;
            if let Some((vr, sim)) = vec_rank_map[idx] {
                rrf += 1.0 / (60.0 + vr as f64);
                vsim = Some(sim);
            }
            (idx, rrf, vsim)
        })
        .collect();

    fused.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    fused.truncate(top_k);

    fused
        .into_iter()
        .enumerate()
        .map(|(i, (idx, rrf, vsim))| {
            let c = &candidates[idx];
            let snippet: String = strip_notion_boilerplate(&c.plain_text).chars().take(2000).collect();
            RankedEvidence {
                citation_no: i + 1,
                block_id: c.block_id,
                asset_public_id: c.asset_public_id.clone(),
                source_system: c.source_system.clone(),
                asset_title: c.asset_title.clone(),
                dept_code: c.dept_code.clone(),
                folder_trail: c.folder_trail.clone(),
                external_url: c.external_url.clone(),
                is_reference_archive: c.is_reference_archive,
                block_index: c.block_index,
                block_kind: c.block_kind.clone(),
                block_title: c.block_title.clone(),
                location_label: c.location_label.clone(),
                headers: c.headers.clone(),
                rows: c.rows.clone(),
                snippet,
                full_text: c.plain_text.clone(),
                period_months: c.period_months.clone(),
                topic_tags: c.topic_tags.clone(),
                rrf_score: rrf,
                vec_sim: vsim,
            }
        })
        .collect()
}

pub fn strip_notion_boilerplate(raw: &str) -> String {
    raw.lines()
        .filter(|line| {
            let t = line.trim();
            !t.starts_with("[소속 부서:")
                && !t.starts_with("[수집 방식:")
                && !t.starts_with("[원본 위치:")
                && !t.starts_with("[원본 ID:")
        })
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string()
}

fn clean_md_cell(raw: &str) -> String {
    raw.trim()
        .trim_matches('*')
        .trim_matches('_')
        .trim_matches('`')
        .trim()
        .to_string()
}

fn is_md_separator_line(line: &str) -> bool {
    let t = line.trim();
    t.starts_with('|')
        && t.contains("---")
        && t.chars().all(|c| matches!(c, '|' | '-' | ':' | ' ' | '\t'))
}

fn has_markdown_pipe_table(text: &str) -> bool {
    let mut prev_pipe = false;
    for line in text.lines() {
        let t = line.trim();
        if prev_pipe && is_md_separator_line(t) {
            return true;
        }
        prev_pipe = t.starts_with('|') && t.matches('|').count() >= 2;
    }
    false
}

fn parse_pipe_row(line: &str) -> Vec<String> {
    let mut s = line.trim();
    if let Some(rest) = s.strip_prefix('|') {
        s = rest;
    }
    if let Some(rest) = s.strip_suffix('|') {
        s = rest;
    }
    s.split('|').map(clean_md_cell).collect()
}

fn extract_markdown_pipe_tables(text: &str) -> Vec<(String, Vec<String>, Vec<Vec<String>>)> {
    let mut out = Vec::new();
    let lines: Vec<&str> = text.lines().collect();
    let mut current_section = String::new();
    let mut i = 0usize;

    while i < lines.len() {
        let t = lines[i].trim();
        if t.starts_with('#') {
            current_section = t.trim_start_matches('#').trim().to_string();
            i += 1;
            continue;
        }
        if i + 1 < lines.len()
            && t.starts_with('|')
            && t.matches('|').count() >= 2
            && is_md_separator_line(lines[i + 1])
        {
            let headers = parse_pipe_row(t);
            let mut rows: Vec<Vec<String>> = Vec::new();
            i += 2;
            let mut non_table_streak = 0usize;
            while i < lines.len() {
                let rt = lines[i].trim();
                if rt.starts_with('#') {
                    break;
                }
                if rt.starts_with('|') && rt.matches('|').count() >= 2 {
                    rows.push(parse_pipe_row(rt));
                    non_table_streak = 0;
                    i += 1;
                } else if rt.is_empty() || rt.starts_with('▼') || rt.starts_with('▲') {
                    i += 1;
                } else {
                    non_table_streak += 1;
                    if non_table_streak >= 2 {
                        break;
                    }
                    i += 1;
                }
            }
            if headers.len() >= 2 && !rows.is_empty() {
                out.push((current_section.clone(), headers, rows));
            }
            continue;
        }
        i += 1;
    }
    out
}

fn infer_default_year(ctx: &str) -> Option<u32> {
    let mut years = BTreeSet::new();
    let bytes = ctx.as_bytes();
    for i in 0..bytes.len() {
        if i + 4 <= bytes.len() && bytes[i..i + 4].iter().all(u8::is_ascii_digit) {
            let prev_d = i > 0 && bytes[i - 1].is_ascii_digit();
            let next_d = i + 4 < bytes.len() && bytes[i + 4].is_ascii_digit();
            if !prev_d && !next_d {
                if let Ok(s) = std::str::from_utf8(&bytes[i..i + 4]) {
                    if let Ok(y) = s.parse::<u32>() {
                        if (2023..=2029).contains(&y) {
                            years.insert(y);
                        }
                    }
                }
            }
        }
    }
    if years.len() == 1 {
        years.into_iter().next()
    } else {
        None
    }
}

fn parse_table_period_month(raw: &str, default_year: Option<u32>) -> Option<String> {
    let clean = clean_md_cell(raw);
    if clean.is_empty() {
        return None;
    }
    let ms = extract_period_months(&clean);
    if ms.len() == 1 {
        return Some(ms[0].clone());
    }
    let no_bun = clean.trim_end_matches("분").trim();
    if no_bun.len() == 4 && no_bun.bytes().all(|b| b.is_ascii_digit()) {
        if let (Ok(yy), Ok(mm)) = (no_bun[..2].parse::<u32>(), no_bun[2..4].parse::<u32>()) {
            if (24..=29).contains(&yy) && (1..=12).contains(&mm) {
                return Some(format!("20{yy:02}-{mm:02}"));
            }
        }
    }
    if let Some(yr) = default_year {
        if let Some(m_str) = clean.strip_suffix('월') {
            let m_t = m_str.trim();
            if !m_t.is_empty() && m_t.len() <= 2 && m_t.bytes().all(|b| b.is_ascii_digit()) {
                if let Ok(mm) = m_t.parse::<u32>() {
                    if (1..=12).contains(&mm) {
                        return Some(format!("{yr:04}-{mm:02}"));
                    }
                }
            }
        }
    }
    None
}

fn parse_numeric_cell(raw: &str) -> Option<f64> {
    let clean_outer = clean_md_cell(raw);
    let t = clean_outer.split(" / ").next().unwrap_or("").trim();
    if t.is_empty() || t.contains('%') || t.contains('▲') || t.contains('▼') || t.contains("대비") {
        return None;
    }
    let has_currency = t.contains('원') || t.contains('만') || t.contains('억');
    if !has_currency
        && ["개", "건", "명", "치식", "일", "개월", "점", "배"]
            .iter()
            .any(|u| t.contains(u))
    {
        return None;
    }
    let neg_paren = t.starts_with('(') && t.ends_with(')');
    let inner = if neg_paren { &t[1..t.len() - 1] } else { t };
    let normalized = inner.replace('\u{2212}', "-");
    let cleaned: String = normalized
        .chars()
        .filter(|c| c.is_ascii_digit() || matches!(c, '.' | '-'))
        .collect();
    if cleaned.is_empty() || cleaned == "-" || cleaned == "." {
        return None;
    }
    let val = cleaned.parse::<f64>().ok()?;
    Some(if neg_paren { -val } else { val })
}

fn unit_multiplier(label: &str) -> (i64, &'static str) {
    if label.contains("억원") || label.contains("(억)") {
        (100_000_000, "억원")
    } else if label.contains("백만원") {
        (1_000_000, "백만원")
    } else if label.contains("만원") {
        (10_000, "만원")
    } else if label.contains("천원") {
        (1_000, "천원")
    } else {
        (1, "원")
    }
}

fn is_summary_or_total_label(s: &str) -> bool {
    let t = clean_md_cell(s);
    let low = t.to_ascii_lowercase();
    matches!(
        t.as_str(),
        "합계" | "총계" | "소계" | "누계" | "평균" | "전체" | "계" | "상반기" | "하반기" | "연간" | "누적"
    ) || matches!(low.as_str(), "total" | "subtotal" | "grand total" | "sum" | "avg")
        || t.starts_with("합계(")
        || t.starts_with("총계(")
}

fn is_period_header(h: &str) -> bool {
    let clean = clean_md_cell(h);
    let low = clean.to_ascii_lowercase();
    clean.contains("연월")
        || clean.contains("기준월")
        || clean.contains("정산월")
        || clean == "월"
        || clean.contains("일자")
        || clean.contains("날짜")
        || clean.contains("기간")
        || low.contains("month")
        || low.contains("date")
        || low == "ym"
}

pub fn aggregate_cross_source_tables(
    intent: &RagQueryIntent,
    evidences: &[RankedEvidence],
) -> MergedAggregation {
    let mut aligned: Vec<AlignedRow> = Vec::new();
    let mut seen_dedup: BTreeSet<(String, String, String, i64)> = BTreeSet::new();

    for ev in evidences {
        let tables: Vec<(String, Vec<String>, Vec<Vec<String>>)> =
            if !ev.headers.is_empty() && !ev.rows.is_empty() {
                vec![(ev.location_label.clone(), ev.headers.clone(), ev.rows.clone())]
            } else {
                let src_text = if !ev.full_text.is_empty() {
                    ev.full_text.as_str()
                } else {
                    ev.snippet.as_str()
                };
                extract_markdown_pipe_tables(src_text)
            };

        for (sec_label, headers, rows) in tables {
            if headers.is_empty() || rows.is_empty() {
                continue;
            }
            let table_ctx = format!("{} {} {} {}", ev.asset_title, ev.block_title, ev.location_label, sec_label);
            let default_year = infer_default_year(&table_ctx);
            let loc_display = if sec_label.is_empty() {
                ev.location_label.clone()
            } else {
                sec_label.clone()
            };

            // Orientation A: Horizontal Wide Table (>= 2 headers parse as YYYY-MM or YYMM or 1월..12월)
            let month_cols: Vec<(usize, String)> = headers
                .iter()
                .enumerate()
                .filter_map(|(idx, h)| {
                    if is_summary_or_total_label(h) || h.contains("대비") || h.contains("증감") {
                        return None;
                    }
                    parse_table_period_month(h, default_year).map(|ym| (idx, ym))
                })
                .collect();

            if month_cols.len() >= 2 {
                let label_col = (0..headers.len())
                    .find(|idx| !month_cols.iter().any(|(mc, _)| mc == idx))
                    .unwrap_or(0);
                let title_matches_topic = intent
                    .target_topic
                    .as_deref()
                    .is_some_and(|tt| ev.topic_tags.iter().any(|t| t == tt) || classify_topics(&table_ctx).iter().any(|t| t == tt));
                let (mult, ulabel) = unit_multiplier(&table_ctx);
                let any_row_matches_kw = !intent.keywords.is_empty()
                    && rows.iter().any(|r| {
                        let rl = r.get(label_col).map(|s| clean_md_cell(s)).unwrap_or_default();
                        !is_summary_or_total_label(&rl) && intent.keywords.iter().any(|k| rl.contains(k))
                    });

                for row in &rows {
                    let row_label = row.get(label_col).map(|s| clean_md_cell(s)).unwrap_or_default();
                    if is_summary_or_total_label(&row_label) {
                        continue;
                    }
                    let row_matches_kw = intent.keywords.is_empty()
                        || intent.keywords.iter().any(|k| row_label.contains(k));
                    if any_row_matches_kw {
                        if !row_matches_kw {
                            continue;
                        }
                    } else {
                        if !title_matches_topic && !row_matches_kw {
                            continue;
                        }
                        if let Some(ref tt) = intent.target_topic {
                            let rtopics = classify_topics(&row_label);
                            if !rtopics.is_empty() && !rtopics.iter().any(|t| t == tt) {
                                continue;
                            }
                        }
                    }
                    for (c_idx, ym) in &month_cols {
                        if !intent.expected_months.is_empty() && !intent.expected_months.contains(ym) {
                            continue;
                        }
                        let raw_val = row.get(*c_idx).map(|s| s.trim()).unwrap_or("");
                        if let Some(num) = parse_numeric_cell(raw_val) {
                            let krw = (num * (mult as f64)).round() as i64;
                            let item_lbl = if row_label.is_empty() {
                                ev.block_title.clone()
                            } else {
                                row_label.clone()
                            };
                            let key = (ym.clone(), ev.source_system.clone(), item_lbl.clone(), krw);
                            if seen_dedup.insert(key) {
                                aligned.push(AlignedRow {
                                    month: ym.clone(),
                                    entity_or_item: item_lbl,
                                    raw_value: raw_val.to_string(),
                                    unit_label: ulabel.to_string(),
                                    amount_krw: krw,
                                    citation_no: ev.citation_no,
                                    asset_title: ev.asset_title.clone(),
                                    location_label: loc_display.clone(),
                                    source_system: ev.source_system.clone(),
                                });
                            }
                        }
                    }
                }
                continue;
            }

            // Orientation B: Vertical Table (Period column + Metric column)
            let mut period_col: Option<usize> = headers.iter().position(|h| is_period_header(h));
            if period_col.is_none() {
                for c_idx in 0..headers.len() {
                    let sample_hits = rows
                        .iter()
                        .take(10)
                        .filter(|r| {
                            r.get(c_idx)
                                .and_then(|v| parse_table_period_month(v, default_year))
                                .is_some()
                        })
                        .count();
                    if sample_hits > 0 && sample_hits * 2 >= rows.len().min(10) {
                        period_col = Some(c_idx);
                        break;
                    }
                }
            }
            let Some(p_col) = period_col else {
                continue;
            };

            let mut best_val_col: Option<(usize, i32)> = None;
            for (c_idx, h) in headers.iter().enumerate() {
                if c_idx == p_col {
                    continue;
                }
                let h_clean = clean_md_cell(h);
                let h_low = h_clean.to_ascii_lowercase();
                if [
                    "건수", "개수", "치식", "(개)", "(건)", "(명)", "수량", "율", "%",
                    "집계치", "제작현황표", "구성", "비고", "근거", "대비", "증감", "count", "rate",
                ]
                .iter()
                .any(|ban| h_clean.contains(ban) || h_low.contains(ban))
                {
                    continue;
                }
                let kw_hit = intent
                    .keywords
                    .iter()
                    .any(|kw| h_clean.contains(kw) || h_low.contains(&kw.to_ascii_lowercase()));
                let fin_marker = ["원", "금액", "합계", "매출", "수납", "기공", "광고", "비용", "지급", "정산", "단가"]
                    .iter()
                    .any(|m| h_clean.contains(m));
                if intent.target_topic.is_some() && !kw_hit && !fin_marker {
                    continue;
                }
                let num_hits = rows
                    .iter()
                    .take(10)
                    .filter(|r| r.get(c_idx).and_then(|v| parse_numeric_cell(v)).is_some())
                    .count();
                if num_hits == 0 {
                    continue;
                }
                let mut score = 1i32;
                if kw_hit {
                    score += 10;
                }
                if fin_marker {
                    score += 4;
                }
                if best_val_col.map(|(_, bs)| score > bs).unwrap_or(true) {
                    best_val_col = Some((c_idx, score));
                }
            }
            let Some((v_col, _)) = best_val_col else {
                continue;
            };

            let label_col = (0..headers.len()).find(|&idx| idx != p_col && idx != v_col);
            let unit_ctx = format!("{} {} {} {}", headers[v_col], ev.block_title, ev.asset_title, sec_label);
            let (mult, ulabel) = unit_multiplier(&unit_ctx);

            for row in &rows {
                let p_raw = row.get(p_col).map(|s| clean_md_cell(s)).unwrap_or_default();
                if is_summary_or_total_label(&p_raw) {
                    continue;
                }
                let lbl_raw = label_col
                    .and_then(|lc| row.get(lc))
                    .map(|s| clean_md_cell(s))
                    .unwrap_or_default();
                if is_summary_or_total_label(&lbl_raw) {
                    continue;
                }
                let Some(ym) = parse_table_period_month(&p_raw, default_year) else {
                    continue;
                };
                if !intent.expected_months.is_empty() && !intent.expected_months.contains(&ym) {
                    continue;
                }
                let raw_val = row.get(v_col).map(|s| s.trim()).unwrap_or("");
                if let Some(num) = parse_numeric_cell(raw_val) {
                    let krw = (num * (mult as f64)).round() as i64;
                    let item_lbl = if !lbl_raw.is_empty() {
                        lbl_raw
                    } else if !sec_label.is_empty() {
                        sec_label.clone()
                    } else {
                        ev.block_title.clone()
                    };
                    let key = (ym.clone(), ev.source_system.clone(), item_lbl.clone(), krw);
                    if seen_dedup.insert(key) {
                        aligned.push(AlignedRow {
                            month: ym,
                            entity_or_item: item_lbl,
                            raw_value: raw_val.to_string(),
                            unit_label: ulabel.to_string(),
                            amount_krw: krw,
                            citation_no: ev.citation_no,
                            asset_title: ev.asset_title.clone(),
                            location_label: loc_display.clone(),
                            source_system: ev.source_system.clone(),
                        });
                    }
                }
            }
        }
    }

    aligned.sort_by(|a, b| a.month.cmp(&b.month).then_with(|| a.citation_no.cmp(&b.citation_no)));

    let mut by_month: BTreeMap<String, (i64, usize, BTreeSet<String>, BTreeSet<usize>)> =
        BTreeMap::new();
    let mut by_year: BTreeMap<String, (i64, BTreeSet<String>, usize)> = BTreeMap::new();
    let mut by_source: BTreeMap<String, (i64, usize)> = BTreeMap::new();
    let mut grand_total_krw = 0i64;

    for r in &aligned {
        grand_total_krw += r.amount_krw;
        let m_entry = by_month.entry(r.month.clone()).or_default();
        m_entry.0 += r.amount_krw;
        m_entry.1 += 1;
        m_entry.2.insert(r.source_system.clone());
        m_entry.3.insert(r.citation_no);

        let year = r.month.get(..4).unwrap_or("").to_string();
        let y_entry = by_year.entry(year).or_default();
        y_entry.0 += r.amount_krw;
        y_entry.1.insert(r.month.clone());
        y_entry.2 += 1;

        let s_entry = by_source.entry(r.source_system.clone()).or_default();
        s_entry.0 += r.amount_krw;
        s_entry.1 += 1;
    }

    let mut overlap_warnings = Vec::new();
    let monthly_rollups: Vec<MonthlyRollup> = by_month
        .iter()
        .map(|(m, (tot, cnt, srcs, cits))| {
            if srcs.len() > 1 {
                overlap_warnings.push(format!(
                    "{m}: 복수 출처({})에서 동시 집계됨 — 중복 여부를 엑셀 상세 탭에서 확인하세요.",
                    srcs.iter().cloned().collect::<Vec<_>>().join(" + ")
                ));
            }
            MonthlyRollup {
                month: m.clone(),
                total_krw: *tot,
                row_count: *cnt,
                sources: srcs.iter().cloned().collect(),
                citation_nos: cits.iter().copied().collect(),
            }
        })
        .collect();

    let mut annual_rollups = Vec::new();
    let mut prev_yr_total: Option<i64> = None;
    for (y, (tot, mset, rcnt)) in &by_year {
        let yoy = prev_yr_total.and_then(|p| {
            if p != 0 {
                Some(((*tot - p) as f64 / (p as f64)) * 100.0)
            } else {
                None
            }
        });
        annual_rollups.push(AnnualRollup {
            year: y.clone(),
            total_krw: *tot,
            covered_months_count: mset.len(),
            row_count: *rcnt,
            yoy_growth_pct: yoy,
        });
        prev_yr_total = Some(*tot);
    }

    let source_rollups: Vec<SourceRollup> = by_source
        .into_iter()
        .map(|(src, (tot, cnt))| SourceRollup {
            source_system: src,
            total_krw: tot,
            row_count: cnt,
        })
        .collect();

    let missing_months: Vec<String> = intent
        .expected_months
        .iter()
        .filter(|m| !by_month.contains_key(*m))
        .cloned()
        .collect();

    let total_aligned_rows = aligned.len();
    aligned.truncate(300);

    MergedAggregation {
        metric_label: intent.target_label.clone(),
        grand_total_krw,
        total_aligned_rows,
        annual_rollups,
        monthly_rollups,
        source_rollups,
        missing_months,
        overlap_warnings,
        aligned_rows: aligned,
    }
}

fn extract_iso_dates_in_line(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let bytes = line.as_bytes();
    for i in 0..bytes.len() {
        if i + 10 <= bytes.len()
            && bytes[i..i + 4].iter().all(u8::is_ascii_digit)
            && bytes[i + 4] == b'-'
            && bytes[i + 5..i + 7].iter().all(u8::is_ascii_digit)
            && bytes[i + 7] == b'-'
            && bytes[i + 8..i + 10].iter().all(u8::is_ascii_digit)
        {
            if let Ok(s) = std::str::from_utf8(&bytes[i..i + 10]) {
                out.push(s.to_string());
            }
        }
    }
    out
}

fn clean_md_links_and_text(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw.trim();
    while let Some(open_b) = rest.find('[') {
        out.push_str(&rest[..open_b]);
        let after_b = &rest[open_b + 1..];
        if let Some(close_b) = after_b.find("](") {
            let label = &after_b[..close_b];
            let after_p = &after_b[close_b + 2..];
            if let Some(close_p) = after_p.find(')') {
                out.push_str(label);
                rest = &after_p[close_p + 1..];
                continue;
            }
        }
        out.push('[');
        rest = after_b;
    }
    out.push_str(rest);
    out.replace("**", "").trim().to_string()
}

fn classify_task_category(title: &str, body: &str) -> &'static str {
    if title.contains("산업바우처") || title.contains("수출바우처") {
        "산업·수출바우처"
    } else if title.contains("벤처확인") || title.contains("전담부서") || title.contains("연구개발전담") {
        "벤처확인·전담부서"
    } else if title.contains("식약처")
        || title.contains("제조업")
        || title.contains("위탁제조")
        || title.contains("품질책임자")
        || title.contains("[2단계]")
        || title.contains("[3단계]")
        || title.contains("[4단계]")
        || title.contains("[1단계]")
        || title.contains("제조신고")
        || title.contains("신고 품목")
        || title.contains("조직도 초안")
        || body.contains("메디행정사")
        || body.contains("위탁제조")
        || body.contains("제조업 허가")
    {
        "식약처 제조업허가"
    } else if title.contains("창업도약")
        || title.contains("창업중심")
        || title.contains("신성장")
        || title.contains("글로벌강소")
        || title.contains("TIPS")
        || title.contains("수출성장")
    {
        "정부지원·창업패키지"
    } else if title.contains("상표")
        || title.contains("특허")
        || title.contains("마드리드")
        || title.contains("[ZERONATE]")
        || title.contains("[MARTH]")
        || title.contains("[0N8]")
    {
        "상표·특허 IP"
    } else if title.contains("[결정 요청]") {
        "대표님 결정요청"
    } else if title.contains("인수인계") || title.contains("안정화") || title.contains("오버뷰") {
        "인수인계·운영"
    } else {
        "일반 기획·협업"
    }
}

fn add_days_iso(ym_d: &str, days: i32) -> String {
    let parts: Vec<&str> = ym_d.split('-').collect();
    if parts.len() != 3 {
        return ym_d.to_string();
    }
    let (Ok(y), Ok(m), Ok(d)) = (
        parts[0].parse::<i32>(),
        parts[1].parse::<u32>(),
        parts[2].parse::<u32>(),
    ) else {
        return ym_d.to_string();
    };
    let mdays = |yr: i32, mo: u32| -> u32 {
        match mo {
            1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
            4 | 6 | 9 | 11 => 30,
            2 => {
                if (yr % 4 == 0 && yr % 100 != 0) || yr % 400 == 0 {
                    29
                } else {
                    28
                }
            }
            _ => 30,
        }
    };
    let mut cy = y;
    let mut cm = m;
    let mut cd = d as i32 + days;
    while cd > mdays(cy, cm) as i32 {
        cd -= mdays(cy, cm) as i32;
        cm += 1;
        if cm > 12 {
            cm = 1;
            cy += 1;
        }
    }
    format!("{cy:04}-{cm:02}-{cd:02}")
}

fn is_generic_outline_bullet(s: &str) -> bool {
    let t = s.trim();
    if t.is_empty() {
        return true;
    }
    if [
        "기본 입력 항목",
        "사업계획 요약",
        "사업계획서 작성",
        "바우처 사용계획서",
        "홈페이지에 입력하고 임시저장",
    ]
    .contains(&t)
    {
        return true;
    }
    let ch_cnt = t.chars().count();
    let starts_num = t
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_digit());
    starts_num && ch_cnt <= 16 && !t.contains("확인") && !t.contains("제출") && !t.contains("발급")
}

fn period_bucket_for(due_end: &str, anchor: &str) -> String {
    if due_end.is_empty() {
        return "기한 미정".to_string();
    }
    if due_end < anchor {
        return "선행 (~1/3)".to_string();
    }
    if anchor.starts_with("2027-01") {
        if due_end <= "2027-01-10" {
            "1월 1주차 (~1/10)".to_string()
        } else if due_end <= "2027-01-17" {
            "1월 2주차 (1/11~17)".to_string()
        } else if due_end <= "2027-01-31" {
            "1월 하순 (1/18~31)".to_string()
        } else if due_end <= "2027-02-28" {
            "2027-02".to_string()
        } else {
            "2027-03 이후".to_string()
        }
    } else {
        due_end.get(..7).unwrap_or("기타").to_string()
    }
}

fn iso_to_days_approx(iso: &str) -> Option<i32> {
    let parts: Vec<&str> = iso.split('-').collect();
    if parts.len() != 3 {
        return None;
    }
    let y: i32 = parts[0].parse().ok()?;
    let m: i32 = parts[1].parse().ok()?;
    let d: i32 = parts[2].parse().ok()?;
    Some(y * 365 + (m - 1) * 30 + d)
}

fn classify_functional_dept(
    dept_code: &str,
    category: &str,
    assignee: &str,
    title: &str,
    body: &str,
) -> String {
    match dept_code {
        "finance" => return "재무 · 회계".to_string(),
        "marketing" => return "마케팅 · 해외영업".to_string(),
        "hr" => return "인사 · 조직/R&D".to_string(),
        "ops_support" => return "기공소 · 운영지원".to_string(),
        _ => {}
    }
    if category == "식약처 제조업허가" || assignee.contains("메디행정사") {
        "인허가 · 메디행정사".to_string()
    } else if category == "상표·특허 IP" || title.contains("상표") || title.contains("특허") {
        "법무 · 상표/특허 IP".to_string()
    } else if title.contains("재무") || title.contains("세금계산서") || title.contains("지급") || title.contains("상계") || body.contains("재무팀") {
        "재무 · 정산 협업".to_string()
    } else if title.contains("해외") || body.contains("해외영업팀") || title.contains("마케팅") || title.contains("회사소개서") {
        "해외영업 · 마케팅".to_string()
    } else if category == "벤처확인·전담부서" || title.contains("인력") || title.contains("안전·보건") || title.contains("포상") {
        "인사 · 조직/R&D".to_string()
    } else if category == "대표님 결정요청" || title.contains("[결정 요청]") {
        "경영진 · 대표님 결정".to_string()
    } else {
        "전략기획실".to_string()
    }
}

fn compute_speed_accuracy_metrics(
    task: &ScheduleTaskItem,
    anchor: &str,
    body: &str,
) -> (u8, u8, u8, String, String) {
    let days_diff = match (iso_to_days_approx(&task.due_end), iso_to_days_approx(anchor)) {
        (Some(e), Some(a)) => e - a,
        _ => 14,
    };
    let mut speed: i32 = if days_diff < 0 {
        92
    } else if days_diff <= 2 {
        90
    } else if days_diff <= 6 {
        80
    } else if days_diff <= 13 {
        66
    } else if days_diff <= 27 {
        48
    } else if days_diff <= 55 {
        32
    } else {
        20
    };
    if task.priority.contains("높음") || task.priority.contains("긴급") {
        speed += 6;
    }
    if task.status == "대표님 컨펌 대기" {
        speed += 5;
    }

    let mut acc: i32 = match task.category.as_str() {
        "식약처 제조업허가" => 84,
        "대표님 결정요청" => 82,
        "상표·특허 IP" => 80,
        "산업·수출바우처" => 76,
        "벤처확인·전담부서" => 74,
        "정부지원·창업패키지" => 66,
        "인수인계·운영" => 58,
        _ => 46,
    };
    let combined = format!("{} {}", task.title, body);
    if ["제출", "계약", "신고", "허가", "지급", "세금", "증빙", "최종 검토", "명부", "승인"]
        .iter()
        .any(|k| combined.contains(k))
    {
        acc += 9;
    }
    if task.priority.contains("높음") {
        acc += 5;
    }
    if !task.predecessor_links.is_empty() {
        acc += 4;
    }
    if ["게스트", "안내", "초안", "탐색", "공고 확인"].iter().any(|k| task.title.contains(k)) {
        acc -= 12;
    }

    // Deterministic micro-spread (-3..+3) from title hash to reduce point overlap on scatter
    let mut h: u32 = 2166136261;
    for b in task.title.as_bytes() {
        h ^= *b as u32;
        h = h.wrapping_mul(16777619);
    }
    let jx = ((h % 7) as i32) - 3;
    let jy = (((h >> 4) % 7) as i32) - 3;

    let speed_u8 = (speed + jx).clamp(12, 98) as u8;
    let acc_u8 = (acc + jy).clamp(16, 98) as u8;
    let imp_u8 = (((speed_u8 as u16) * 52 + (acc_u8 as u16) * 48) / 100).clamp(10, 99) as u8;

    let (quadrant, rationale) = match (speed_u8 >= 55, acc_u8 >= 55) {
        (true, true) => (
            "Q1_URGENT_PRECISE".to_string(),
            format!("마감 임박(속도 {speed_u8}) + 공식 제출·인허가·의사결정 정확성({acc_u8}) 동시 필수"),
        ),
        (false, true) => (
            "Q2_DEEP_PRECISE".to_string(),
            format!("기한 여유(속도 {speed_u8})가 있으나 서류·법무·허가 정확도({acc_u8})가 핵심"),
        ),
        (true, false) => (
            "Q3_FAST_EXEC".to_string(),
            format!("신속 처리(속도 {speed_u8})가 중요한 단기 실행·협업 과업(정확성 {acc_u8})"),
        ),
        (false, false) => (
            "Q4_PLANNED".to_string(),
            format!("중장기 계획 관리 과업(속도 {speed_u8} · 정확성 {acc_u8})"),
        ),
    };
    (speed_u8, acc_u8, imp_u8, quadrant, rationale)
}

fn strip_iso_time_suffix(raw: &str) -> String {
    let t = raw.trim();
    if let Some((date_part, _)) = t.split_once('T') {
        if date_part.len() == 10 {
            return date_part.to_string();
        }
    }
    t.to_string()
}

pub fn extract_schedule_briefing(
    candidates: &[RagCandidateBlock],
    intent: &RagQueryIntent,
) -> ScheduleBriefing {
    let anchor = if intent.schedule_anchor_date.is_empty() {
        "2026-12-28".to_string()
    } else {
        intent.schedule_anchor_date.clone()
    };
    let anchor_plus_7 = add_days_iso(&anchor, 6);

    let mut upcoming_tasks = Vec::new();
    let mut prior_tasks = Vec::new();
    let mut pending_decisions = Vec::new();
    let mut handover_docs = Vec::new();
    let mut seen_assets = BTreeSet::new();
    let mut explicit_relations: BTreeMap<String, Vec<String>> = BTreeMap::new();

    for c in candidates {
        if !intent.cross_dept_overview
            && !intent.inferred_dept.is_empty()
            && c.dept_code != intent.inferred_dept
        {
            continue;
        }
        if !seen_assets.insert(c.asset_id) {
            continue;
        }

        let clean = strip_notion_boilerplate(&c.plain_text);
        let mut status = String::new();
        let mut due_raw = String::new();
        let mut decision_due_raw = String::new();
        let mut priority = String::new();
        let mut assignee = String::new();
        let mut raw_actions = Vec::new();
        let mut narrative_lines: Vec<String> = Vec::new();
        let mut rel_titles: Vec<String> = Vec::new();

        for line in clean.lines() {
            let t = line.trim();
            if let Some(v) = t
                .strip_prefix("- **상태**:")
                .or_else(|| t.strip_prefix("- **진행 상태**:"))
            {
                status = v.trim().to_string();
            } else if let Some(v) = t.strip_prefix("- **업무 마감일**:") {
                let dv = strip_iso_time_suffix(v);
                if dv.contains("202") {
                    due_raw = dv;
                }
            } else if let Some(v) = t
                .strip_prefix("- **최종 의사결정 마감일(입력)**:")
                .or_else(|| t.strip_prefix("- **희망 의사결정 마감일(입력)**:"))
                .or_else(|| t.strip_prefix("- **마감일**:"))
                .or_else(|| t.strip_prefix("- **기간**:"))
            {
                let dv = strip_iso_time_suffix(v);
                if dv.contains("202") && decision_due_raw.is_empty() {
                    decision_due_raw = dv;
                }
            } else if let Some(v) = t.strip_prefix("- **우선순위**:") {
                priority = v.trim().to_string();
            } else if let Some(v) = t.strip_prefix("- **긴급도**:") {
                if priority.is_empty() {
                    priority = v.trim().to_string();
                }
            } else if let Some(v) = t
                .strip_prefix("- **담당 주체**:")
                .or_else(|| t.strip_prefix("- **팀**:"))
            {
                if assignee.is_empty() {
                    assignee = clean_md_links_and_text(v);
                }
            } else if let Some(v) = t.strip_prefix("- **관련 작업**:") {
                let rel = clean_md_links_and_text(v);
                if !rel.is_empty() {
                    rel_titles.push(rel);
                }
            } else if let Some(todo) = t.strip_prefix("- [ ] ").or_else(|| t.strip_prefix("- [x] ")) {
                if raw_actions.len() < 8 {
                    let cl = clean_md_links_and_text(todo);
                    if !cl.is_empty() {
                        raw_actions.push(cl.chars().take(120).collect::<String>());
                    }
                }
            } else if !t.is_empty()
                && !t.starts_with('#')
                && !t.starts_with("- **")
                && !t.starts_with('|')
                && !t.starts_with("---")
                && !t.starts_with("> **연결")
            {
                let stripped = t
                    .trim_start_matches("[콜아웃]")
                    .trim_start_matches("- ")
                    .trim();
                let cl = clean_md_links_and_text(stripped);
                if cl.chars().count() >= 12 && !is_generic_outline_bullet(&cl) && narrative_lines.len() < 3 {
                    narrative_lines.push(cl.chars().take(150).collect());
                }
            }
        }

        if due_raw.is_empty() && !decision_due_raw.is_empty() {
            due_raw = decision_due_raw;
        }
        if !rel_titles.is_empty() {
            explicit_relations.insert(c.asset_public_id.clone(), rel_titles);
        }

        let mut action_items: Vec<String> = raw_actions
            .iter()
            .filter(|a| !is_generic_outline_bullet(a))
            .cloned()
            .collect();
        if action_items.is_empty() && !raw_actions.is_empty() {
            action_items.push(format!(
                "세부 작성 항목 {}건 점검 ({} 등)",
                raw_actions.len(),
                raw_actions.iter().take(2).cloned().collect::<Vec<_>>().join(" · ")
            ));
        }

        let summary_line = if !narrative_lines.is_empty() {
            narrative_lines.iter().take(2).cloned().collect::<Vec<_>>().join(" / ")
        } else if let Some(first_act) = action_items.first() {
            first_act.clone()
        } else {
            String::new()
        };

        let dates = extract_iso_dates_in_line(&due_raw);
        let due_start = dates.first().cloned().unwrap_or_default();
        let due_end = dates.last().cloned().unwrap_or_default();
        let category = classify_task_category(&c.asset_title, &clean).to_string();
        let period_bucket = period_bucket_for(&due_end, &anchor);
        let is_urgent = !due_end.is_empty() && due_end >= anchor && due_end <= anchor_plus_7;
        let functional_dept =
            classify_functional_dept(&c.dept_code, &category, &assignee, &c.asset_title, &clean);

        let mut item = ScheduleTaskItem {
            citation_no: 0,
            asset_public_id: c.asset_public_id.clone(),
            title: c.asset_title.clone(),
            category,
            status: status.clone(),
            due_raw: due_raw.clone(),
            due_start: due_start.clone(),
            due_end: due_end.clone(),
            priority,
            action_items,
            summary_line,
            dept_code: c.dept_code.clone(),
            source_system: c.source_system.clone(),
            assignee,
            period_bucket,
            is_urgent,
            predecessor_links: Vec::new(),
            functional_dept,
            speed_score: 0,
            accuracy_score: 0,
            importance_score: 0,
            quadrant: String::new(),
            matrix_rationale: String::new(),
        };
        let (sp, ac, imp, quad, rat) = compute_speed_accuracy_metrics(&item, &anchor, &clean);
        item.speed_score = sp;
        item.accuracy_score = ac;
        item.importance_score = imp;
        item.quadrant = quad;
        item.matrix_rationale = rat;

        let is_closed = matches!(status.as_str(), "완료" | "보관" | "컨펌 완료/결과 정리");
        let is_handover = c.asset_title.contains("인수인계")
            || c.asset_title.contains("운영 안정화")
            || c.asset_title.contains("오버뷰")
            || c.asset_title.contains("매뉴얼");
        if is_handover && handover_docs.len() < 10 {
            handover_docs.push(item.clone());
        }

        if !due_end.is_empty() && due_end < anchor {
            prior_tasks.push(item.clone());
            if !is_closed && matches!(status.as_str(), "할 일" | "진행 중" | "대표님 컨펌 대기" | "") {
                pending_decisions.push(item);
            }
            continue;
        }

        if is_closed {
            continue;
        }

        let is_decision = status == "대표님 컨펌 대기" || c.asset_title.contains("[결정 요청]");
        if is_decision {
            pending_decisions.push(item.clone());
        }

        if !due_end.is_empty() && due_end >= anchor {
            upcoming_tasks.push(item);
        }
    }

    prior_tasks.sort_by(|a, b| a.due_end.cmp(&b.due_end).then_with(|| a.title.cmp(&b.title)));
    upcoming_tasks.sort_by(|a, b| {
        a.due_end
            .cmp(&b.due_end)
            .then_with(|| a.due_start.cmp(&b.due_start))
            .then_with(|| a.title.cmp(&b.title))
    });
    pending_decisions.sort_by(|a, b| b.due_end.cmp(&a.due_end).then_with(|| a.title.cmp(&b.title)));
    pending_decisions.truncate(16);

    // Link pre-anchor predecessor tasks & explicit related-task links onto each post-anchor task
    for task in &mut upcoming_tasks {
        let mut links: Vec<PredecessorLink> = Vec::new();
        let mut seen_link_ids: BTreeSet<String> = BTreeSet::new();

        if let Some(rels) = explicit_relations.get(&task.asset_public_id) {
            for rel_title in rels {
                if let Some(matched) = prior_tasks
                    .iter()
                    .find(|p| p.title.contains(rel_title) || rel_title.contains(&p.title))
                {
                    if seen_link_ids.insert(matched.asset_public_id.clone()) {
                        links.push(PredecessorLink {
                            asset_public_id: matched.asset_public_id.clone(),
                            title: matched.title.clone(),
                            due_raw: matched.due_raw.clone(),
                            due_end: matched.due_end.clone(),
                            status: if matched.status.is_empty() { "선행".to_string() } else { matched.status.clone() },
                            relation_note: "노션 관련 작업 연결".to_string(),
                        });
                    }
                } else {
                    links.push(PredecessorLink {
                        asset_public_id: String::new(),
                        title: rel_title.clone(),
                        due_raw: String::new(),
                        due_end: String::new(),
                        status: "연관".to_string(),
                        relation_note: "노션 관련 작업 참조".to_string(),
                    });
                }
            }
        }

        // Same-workstream chronological predecessors (prior_tasks, most recent first, up to 3)
        for p in prior_tasks.iter().rev() {
            if links.len() >= 3 {
                break;
            }
            if p.category == task.category && p.asset_public_id != task.asset_public_id {
                if seen_link_ids.insert(p.asset_public_id.clone()) {
                    links.push(PredecessorLink {
                        asset_public_id: p.asset_public_id.clone(),
                        title: p.title.clone(),
                        due_raw: p.due_raw.clone(),
                        due_end: p.due_end.clone(),
                        status: if p.status.is_empty() { "선행".to_string() } else { p.status.clone() },
                        relation_note: format!("동일 갈래({}) 선행 일정", task.category),
                    });
                }
            }
        }
        task.predecessor_links = links;
        if !task.predecessor_links.is_empty() && task.accuracy_score < 94 {
            task.accuracy_score = (task.accuracy_score + 4).min(98);
            task.importance_score =
                (((task.speed_score as u16) * 52 + (task.accuracy_score as u16) * 48) / 100) as u8;
        }
    }

    // Build WorkstreamChain summaries
    let mut stream_names: BTreeSet<String> = BTreeSet::new();
    for t in &upcoming_tasks {
        stream_names.insert(t.category.clone());
    }
    for p in &prior_tasks {
        if upcoming_tasks.iter().any(|u| u.category == p.category) {
            stream_names.insert(p.category.clone());
        }
    }

    let mut workstreams = Vec::new();
    for (idx, sname) in stream_names.into_iter().enumerate() {
        let pres: Vec<&ScheduleTaskItem> = prior_tasks.iter().filter(|t| t.category == sname).collect();
        let posts: Vec<&ScheduleTaskItem> = upcoming_tasks.iter().filter(|t| t.category == sname).collect();
        let completed_pre = pres
            .iter()
            .filter(|t| matches!(t.status.as_str(), "완료" | "컨펌 완료/결과 정리"))
            .count();
        let fw_cnt = posts.iter().filter(|t| t.is_urgent).count();
        let pend_cnt = pending_decisions.iter().filter(|t| t.category == sname).count();
        let owner_hint = posts
            .iter()
            .chain(pres.iter())
            .find(|t| !t.assignee.is_empty())
            .map(|t| t.assignee.clone())
            .unwrap_or_else(|| "전략기획본부".to_string());

        let pre_milestones: Vec<PredecessorLink> = pres
            .iter()
            .rev()
            .take(4)
            .map(|p| PredecessorLink {
                asset_public_id: p.asset_public_id.clone(),
                title: p.title.clone(),
                due_raw: p.due_raw.clone(),
                due_end: p.due_end.clone(),
                status: if p.status.is_empty() { "선행".to_string() } else { p.status.clone() },
                relation_note: p.summary_line.clone(),
            })
            .collect();

        let pre_summary = if pres.is_empty() {
            "기준일 이전 선행 기록 없음 (신규 착수)".to_string()
        } else {
            let names: Vec<String> = pres
                .iter()
                .rev()
                .take(2)
                .map(|p| {
                    let mmdd = p.due_end.get(5..).unwrap_or(&p.due_end).replace('-', "/");
                    format!("{mmdd} {}", p.title.chars().take(24).collect::<String>())
                })
                .collect();
            format!("선행 {}건 (완료 {}건): {}", pres.len(), completed_pre, names.join(" · "))
        };
        let post_summary = if posts.is_empty() {
            "예정 과업 없음".to_string()
        } else {
            let names: Vec<String> = posts
                .iter()
                .take(2)
                .map(|t| {
                    let mmdd = t.due_end.get(5..).unwrap_or(&t.due_end).replace('-', "/");
                    format!("{mmdd} {}", t.title.chars().take(24).collect::<String>())
                })
                .collect();
            format!("예정 {}건 (긴급 {}건): {}", posts.len(), fw_cnt, names.join(" · "))
        };
        let dependency_note = if !pres.is_empty() && !posts.is_empty() {
            format!(
                "~1/3 선행 {}건 완료·점검 결과를 바탕으로 1/4 이후 {}건 순차 실행",
                pres.len(),
                posts.len()
            )
        } else if !posts.is_empty() {
            format!("1/4 이후 {}건 단독/신규 일정으로 착수", posts.len())
        } else {
            "선행 확인 완료".to_string()
        };

        let mut span_start = String::new();
        let mut span_end = String::new();
        for item in pres.iter().chain(posts.iter()) {
            for d in [&item.due_start, &item.due_end] {
                if d.len() == 10 {
                    if span_start.is_empty() || d < &span_start {
                        span_start = d.clone();
                    }
                    if span_end.is_empty() || d > &span_end {
                        span_end = d.clone();
                    }
                }
            }
        }
        let functional_dept = posts
            .first()
            .or_else(|| pres.first())
            .map(|t| t.functional_dept.clone())
            .unwrap_or_else(|| "전략기획실".to_string());
        let avg_importance = if posts.is_empty() {
            50
        } else {
            let sum: u32 = posts.iter().map(|t| t.importance_score as u32).sum();
            (sum / (posts.len() as u32)).min(99) as u8
        };

        workstreams.push(WorkstreamChain {
            stream_id: format!("ws_{idx}"),
            stream_name: sname,
            owner_hint,
            pre_count: pres.len(),
            completed_pre_count: completed_pre,
            post_count: posts.len(),
            first_week_count: fw_cnt,
            pending_decision_count: pend_cnt,
            pre_summary,
            post_summary,
            dependency_note,
            pre_milestones,
            functional_dept,
            span_start,
            span_end,
            avg_importance,
        });
    }
    workstreams.sort_by(|a, b| {
        b.first_week_count
            .cmp(&a.first_week_count)
            .then_with(|| b.post_count.cmp(&a.post_count))
    });

    let first_week_count = upcoming_tasks
        .iter()
        .filter(|t| {
            (!t.due_start.is_empty() && t.due_start <= anchor_plus_7)
                || (!t.due_end.is_empty() && t.due_end <= anchor_plus_7)
        })
        .count();

    let mut buckets: BTreeMap<String, usize> = BTreeMap::new();
    for t in &upcoming_tasks {
        *buckets.entry(t.period_bucket.clone()).or_default() += 1;
    }
    let order = [
        "1월 1주차 (~1/10)",
        "1월 2주차 (1/11~17)",
        "1월 하순 (1/18~31)",
        "2027-02",
        "2027-03 이후",
    ];
    let mut bucket_counts: Vec<(String, usize)> = Vec::new();
    if anchor.starts_with("2027-01") {
        for lbl in order {
            if let Some(&cnt) = buckets.get(lbl) {
                bucket_counts.push((lbl.to_string(), cnt));
            }
        }
    } else {
        for (k, v) in buckets {
            bucket_counts.push((k, v));
        }
    }

    ScheduleBriefing {
        anchor_date: anchor,
        upcoming_tasks,
        first_week_count,
        pending_decisions,
        handover_docs,
        bucket_counts,
        prior_tasks,
        workstreams,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_korean_25_26_lab_fee_intent() {
        let intent = parse_atlas_query_intent("25~26년 기공료 집계해서 보고해 줘", None, None);
        assert_eq!(intent.period_start, "2025-01");
        assert_eq!(intent.period_end, "2026-12");
        assert_eq!(intent.expected_months.len(), 24);
        assert_eq!(intent.target_topic.as_deref(), Some("lab_fee"));
        assert!(intent.wants_aggregation);
    }

    #[test]
    fn merges_vertical_2025_sheet_and_wide_2026_bq_without_double_counting_totals() {
        let intent = parse_atlas_query_intent("25~26년 기공료 집계", None, None);
        let ev1 = RankedEvidence {
            citation_no: 1,
            block_id: 101,
            asset_public_id: "u1".to_string(),
            source_system: "google_sheets".to_string(),
            asset_title: "25년 외주기공료 정산".to_string(),
            dept_code: "ops_support".to_string(),
            folder_trail: "Drive".to_string(),
            external_url: String::new(),
            is_reference_archive: false,
            block_index: 0,
            block_kind: "sheet_table".to_string(),
            block_title: "월별정산".to_string(),
            location_label: "월별정산".to_string(),
            headers: vec!["기준월".to_string(), "기공소".to_string(), "기공료(만원)".to_string()],
            rows: vec![
                vec!["2025-03".to_string(), "A기공".to_string(), "1,250".to_string()],
                vec!["2025-04".to_string(), "A기공".to_string(), "1,500".to_string()],
                vec!["합계".to_string(), "".to_string(), "2,750".to_string()],
            ],
            snippet: String::new(),
            full_text: String::new(),
            period_months: vec!["2025-03".to_string(), "2025-04".to_string()],
            topic_tags: vec!["lab_fee".to_string()],
            rrf_score: 0.03,
            vec_sim: None,
        };
        let ev2 = RankedEvidence {
            citation_no: 2,
            block_id: 102,
            asset_public_id: "u2".to_string(),
            source_system: "bigquery_view".to_string(),
            asset_title: "26년 기공료 마트".to_string(),
            dept_code: "data_team".to_string(),
            folder_trail: "BigQuery".to_string(),
            external_url: String::new(),
            is_reference_archive: false,
            block_index: 0,
            block_kind: "bq_result_table".to_string(),
            block_title: "mart_lab".to_string(),
            location_label: "mart_lab".to_string(),
            headers: vec!["구분".to_string(), "2026-01".to_string(), "2026-02".to_string()],
            rows: vec![
                vec!["강남본원 기공료".to_string(), "18,000,000".to_string(), "19,500,000".to_string()],
                vec!["총계".to_string(), "18,000,000".to_string(), "19,500,000".to_string()],
            ],
            snippet: String::new(),
            full_text: String::new(),
            period_months: vec!["2026-01".to_string(), "2026-02".to_string()],
            topic_tags: vec!["lab_fee".to_string()],
            rrf_score: 0.029,
            vec_sim: None,
        };

        let merged = aggregate_cross_source_tables(&intent, &[ev1, ev2]);
        assert_eq!(merged.grand_total_krw, 65_000_000);
        assert_eq!(merged.annual_rollups.len(), 2);
        assert_eq!(merged.annual_rollups[0].total_krw, 27_500_000);
        assert_eq!(merged.annual_rollups[1].total_krw, 37_500_000);
        assert_eq!(merged.missing_months.len(), 20);
        assert!(merged.missing_months.contains(&"2025-01".to_string()));
    }

    #[test]
    fn parses_real_notion_markdown_pipe_tables_2025_and_2611() {
        let intent = parse_atlas_query_intent("25~26년 기공료 집계해서 보고해 줘", None, None);
        let md_2025 = "[소속 부서: 전략기획본부]\n## 월별 기공료·치식\n| 월 | 기공료(원) | 치식(개) | 구성 |\n| --- | --- | --- | --- |\n| 1월 | 182,547,466 | 2,057 | 본기공소 |\n| 2월 | 262,077,120 | 2,688 | 본기공소 |\n| **계** | **2,649,854,318** | **29,958** | |\n";
        let md_2611 = "## 2. 전월(2610)과 비교\n| 구분 | 2611 | 2610 | 전월 대비 증감 |\n| --- | --- | --- | --- |\n| **본기공소 의뢰 기공료** | **130,015,000원** | 145,085,000원 | ▼10.4%_0.15억 |\n| 제로네이트 | 123,400,000원 / 1,482개 | 136,100,000원 / 1,608개 | ▼9.3%_0.13억 |\n| **제로랩 기공료 (별도 지급)** | **25,900,000원 / 259개** | 52,900,000원 / 529개 | ▼51.0%_0.27억 |\n## 3. 줄어든 이유\n| 구분 | 2611 | 2610 | 전월 대비 증감 |\n| --- | --- | --- | --- |\n| 총매출 (VAT 포함) | 1,237,381,100원 | 1,480,446,590원 | ▼16.4%_2.43억 |\n";

        let ev1 = RankedEvidence {
            citation_no: 1,
            block_id: 201,
            asset_public_id: "n1".to_string(),
            source_system: "notion_page".to_string(),
            asset_title: "2025년 제로네이트 치식·기공료 (월별·연간)".to_string(),
            dept_code: "strategy".to_string(),
            folder_trail: "Notion".to_string(),
            external_url: String::new(),
            is_reference_archive: false,
            block_index: 0,
            block_kind: "notion_section".to_string(),
            block_title: "Notion 본문".to_string(),
            location_label: "Notion 본문".to_string(),
            headers: vec![],
            rows: vec![],
            snippet: strip_notion_boilerplate(md_2025),
            full_text: md_2025.to_string(),
            period_months: vec![],
            topic_tags: vec!["lab_fee".to_string()],
            rrf_score: 0.03,
            vec_sim: None,
        };
        let ev2 = RankedEvidence {
            citation_no: 2,
            block_id: 202,
            asset_public_id: "n2".to_string(),
            source_system: "notion_page".to_string(),
            asset_title: "2611 기공료 내역".to_string(),
            dept_code: "strategy".to_string(),
            folder_trail: "Notion".to_string(),
            external_url: String::new(),
            is_reference_archive: false,
            block_index: 0,
            block_kind: "notion_section".to_string(),
            block_title: "Notion 본문".to_string(),
            location_label: "Notion 본문".to_string(),
            headers: vec![],
            rows: vec![],
            snippet: strip_notion_boilerplate(md_2611),
            full_text: md_2611.to_string(),
            period_months: vec![],
            topic_tags: vec!["lab_fee".to_string()],
            rrf_score: 0.029,
            vec_sim: None,
        };

        let merged = aggregate_cross_source_tables(&intent, &[ev1, ev2]);
        // 2025: 182,547,466 + 262,077,120 = 444,624,586 (**계** skipped)
        // 2026: 130,015,000 + 25,900,000 (2611) + 145,085,000 + 52,900,000 (2610) = 353,900,000
        assert_eq!(merged.grand_total_krw, 444_624_586 + 353_900_000);
        assert_eq!(merged.annual_rollups.len(), 2);
        assert_eq!(merged.annual_rollups[0].total_krw, 444_624_586);
        assert_eq!(merged.annual_rollups[1].total_krw, 353_900_000);
    }

    #[test]
    fn extracts_jan_4_strategy_schedule_briefing_and_modes() {
        let intent = parse_atlas_query_intent(
            "전략기획실 1월 4일 출근 이후 예정된 전략 기획실 업무 일정 및 내용 요약해 줘",
            None,
            None,
        );
        assert_eq!(intent.query_mode, "schedule_briefing");
        assert_eq!(intent.schedule_anchor_date, "2027-01-04");
        assert_eq!(intent.inferred_dept, "strategy");
        assert!(!intent.wants_aggregation);

        let c1 = RagCandidateBlock {
            block_id: 1,
            asset_id: 158,
            asset_public_id: "u158".to_string(),
            source_system: "notion_page".to_string(),
            asset_title: "[산업바우처] 원클릭 제출과 국민연금 12월 명부 발급".to_string(),
            dept_code: "strategy".to_string(),
            folder_trail: "Notion".to_string(),
            external_url: String::new(),
            is_reference_archive: false,
            block_index: 0,
            block_kind: "notion_section".to_string(),
            block_title: "Notion 본문".to_string(),
            location_label: "Notion 본문".to_string(),
            headers: vec![],
            rows: vec![],
            plain_text: "## 속성 요약\n- **상태**: 할 일\n- **업무 마감일**: 2027-01-04 ~ 2027-01-05\n- **우선순위**: 높음\n- [ ] 국민연금 EDI 명부 발급\n- [ ] [원클릭](https://example.com) 제출".to_string(),
            period_months: vec!["2027-01".to_string()],
            topic_tags: vec![],
            embedding: None,
        };
        let c2 = RagCandidateBlock {
            block_id: 2,
            asset_id: 37,
            asset_public_id: "u37".to_string(),
            source_system: "notion_page".to_string(),
            asset_title: "[BRD] 전략기획실 운영 안정화 방안".to_string(),
            dept_code: "strategy".to_string(),
            folder_trail: "Notion".to_string(),
            external_url: String::new(),
            is_reference_archive: false,
            block_index: 0,
            block_kind: "notion_section".to_string(),
            block_title: "Notion 본문".to_string(),
            location_label: "Notion 본문".to_string(),
            headers: vec![],
            rows: vec![],
            plain_text: "전략기획실 주간 루틴 및 운영 안정화 기준 정리".to_string(),
            period_months: vec![],
            topic_tags: vec!["handover_sop".to_string()],
            embedding: None,
        };
        let sched = extract_schedule_briefing(&[c1, c2], &intent);
        assert_eq!(sched.upcoming_tasks.len(), 1);
        assert_eq!(sched.first_week_count, 1);
        assert_eq!(sched.upcoming_tasks[0].due_end, "2027-01-05");
        assert_eq!(sched.handover_docs.len(), 1);
    }

    #[test]
    fn extracts_embedded_gemini_key_and_links_predecessor_workstreams() {
        let extracted = extract_embedded_gemini_key("  GEMINI_API_KEY=\"AIzaSyDummyKeyForUnitTesting1234567890\" \n");
        assert_eq!(
            extracted.as_deref(),
            Some("AIzaSyDummyKeyForUnitTesting1234567890")
        );

        let intent = parse_atlas_query_intent(
            "부서별 업무 현황 정리해 줘 특히 기획실의 1월 4일 이후 일정과 이전 연관 일정 정리해 줘",
            None,
            None,
        );
        assert!(intent.cross_dept_overview);
        assert_eq!(intent.schedule_anchor_date, "2027-01-04");

        let pre_done = RagCandidateBlock {
            block_id: 10,
            asset_id: 69,
            asset_public_id: "u69".to_string(),
            source_system: "notion_page".to_string(),
            asset_title: "계약금 462만 원 지급 (12/28)".to_string(),
            dept_code: "strategy".to_string(),
            folder_trail: "Notion".to_string(),
            external_url: String::new(),
            is_reference_archive: false,
            block_index: 0,
            block_kind: "notion_section".to_string(),
            block_title: "Notion 본문".to_string(),
            location_label: "Notion 본문".to_string(),
            headers: vec![],
            rows: vec![],
            plain_text: "- **담당 주체**: (주)제로네이트\n- **상태**: 완료\n- **업무 마감일**: 2026-12-28\n메디행정사 제조업 허가 컨설팅 착수금 지급 완료".to_string(),
            period_months: vec!["2026-12".to_string()],
            topic_tags: vec![],
            embedding: None,
        };
        let post_mfds = RagCandidateBlock {
            block_id: 11,
            asset_id: 68,
            asset_public_id: "u68".to_string(),
            source_system: "notion_page".to_string(),
            asset_title: "위탁제조 가능 업체 탐색".to_string(),
            dept_code: "strategy".to_string(),
            folder_trail: "Notion".to_string(),
            external_url: String::new(),
            is_reference_archive: false,
            block_index: 0,
            block_kind: "notion_section".to_string(),
            block_title: "Notion 본문".to_string(),
            location_label: "Notion 본문".to_string(),
            headers: vec![],
            rows: vec![],
            plain_text: "- **담당 주체**: 메디행정사사무소\n- **상태**: 할 일\n- **업무 마감일**: 2027-01-05\n행정사 측이 위탁제조 가능 업체 후보 리스트를 전달 예정\n- [ ] 후보 업체 리스트 수령".to_string(),
            period_months: vec!["2027-01".to_string()],
            topic_tags: vec![],
            embedding: None,
        };
        let post_voucher = RagCandidateBlock {
            block_id: 12,
            asset_id: 160,
            asset_public_id: "u160".to_string(),
            source_system: "notion_page".to_string(),
            asset_title: "[산업바우처] 사업계획서와 바우처 사용계획 작성".to_string(),
            dept_code: "strategy".to_string(),
            folder_trail: "Notion".to_string(),
            external_url: String::new(),
            is_reference_archive: false,
            block_index: 0,
            block_kind: "notion_section".to_string(),
            block_title: "Notion 본문".to_string(),
            location_label: "Notion 본문".to_string(),
            headers: vec![],
            rows: vec![],
            plain_text: "- **상태**: 할 일\n- **업무 마감일**: 2026-12-29 ~ 2027-01-05\n해외영업팀에 받을 것: 전문인력 명단, 2026년 상담회 실적\n- [ ] 기본 입력 항목\n- [ ] 사업계획 요약".to_string(),
            period_months: vec!["2026-12".to_string(), "2027-01".to_string()],
            topic_tags: vec![],
            embedding: None,
        };

        let sched = extract_schedule_briefing(&[pre_done, post_mfds, post_voucher], &intent);
        assert_eq!(sched.prior_tasks.len(), 1);
        assert_eq!(sched.upcoming_tasks.len(), 2);
        let mfds_task = sched.upcoming_tasks.iter().find(|t| t.asset_public_id == "u68").unwrap();
        assert_eq!(mfds_task.predecessor_links.len(), 1);
        assert_eq!(mfds_task.predecessor_links[0].asset_public_id, "u69");
        let voucher_task = sched.upcoming_tasks.iter().find(|t| t.asset_public_id == "u160").unwrap();
        assert!(!voucher_task.summary_line.contains("기본 입력 항목"));
        assert!(voucher_task.action_items[0].contains("세부 작성 항목"));
        assert!(voucher_task.speed_score >= 70 && voucher_task.accuracy_score >= 60);
        assert_eq!(voucher_task.quadrant, "Q1_URGENT_PRECISE");
        assert!(!voucher_task.functional_dept.is_empty());
        let mfds_ws = sched.workstreams.iter().find(|w| w.stream_name == "식약처 제조업허가").unwrap();
        assert_eq!(mfds_ws.span_start, "2026-12-28");
        assert_eq!(mfds_ws.span_end, "2027-01-05");
    }
}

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
    for model in ["gemini-embedding-001", "text-embedding-004"] {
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
                if model == "gemini-embedding-001" {
                    req["outputDimensionality"] = json!(768);
                }
                req
            })
            .collect();
        let (status, resp) = gemini_post_json(api_key, &url, &json!({ "requests": requests })).await?;
        if status == 404 {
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

pub async fn gemini_synthesize_grounded_insight(
    api_key: &str,
    system_prompt: &str,
    user_prompt: &str,
) -> Result<(String, String), String> {
    let clean_prompt = redact_sensitive_for_llm(user_prompt);
    for model in ["gemini-2.5-flash", "gemini-3.6-flash", "gemini-2.0-flash"] {
        let url = format!(
            "https://generativelanguage.googleapis.com/v1beta/models/{model}:generateContent"
        );
        let payload = json!({
            "systemInstruction": { "parts": [{ "text": system_prompt }] },
            "contents": [{ "role": "user", "parts": [{ "text": clean_prompt }] }],
            "generationConfig": { "maxOutputTokens": 2048, "temperature": 0.2 }
        });
        let (status, resp) = gemini_post_json(api_key, &url, &payload).await?;
        if status == 404 {
            continue;
        }
        if status != 200 {
            return Err(format!("Gemini 생성 오류 (HTTP {status})"));
        }
        let text = resp
            .get("candidates")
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
            .unwrap_or_default();
        if !text.trim().is_empty() {
            return Ok((model.to_string(), text.trim().to_string()));
        }
    }
    Err("Gemini 요약 응답을 받지 못했습니다".to_string())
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

    let topics = classify_topics(query);
    let target_topic = topics.first().cloned();
    let target_label = target_topic
        .as_deref()
        .and_then(|tk| CANONICAL_TOPICS.iter().find(|(k, _)| *k == tk).map(|(_, l)| *l))
        .unwrap_or("통합 검색")
        .to_string();

    let stop_words = ["년", "월", "해줘", "알려줘", "보고", "집계", "찾아줘", "해서", "정리", "요약"];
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

    let wants_aggregation = target_topic.as_deref() != Some("handover_sop")
        && (target_topic.is_some()
            || ["집계", "합계", "합산", "추이", "얼마", "정산", "통계", "비교"]
                .iter()
                .any(|w| query.contains(w)));

    RagQueryIntent {
        raw_query: query.to_string(),
        target_topic,
        target_label,
        period_start: start,
        period_end: end,
        expected_months,
        keywords,
        wants_aggregation,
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
        if intent.wants_aggregation && !c.headers.is_empty() && !c.rows.is_empty() {
            lscore += 4.5;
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
            let snippet: String = c.plain_text.chars().take(320).collect();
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
                period_months: c.period_months.clone(),
                topic_tags: c.topic_tags.clone(),
                rrf_score: rrf,
                vec_sim: vsim,
            }
        })
        .collect()
}

fn parse_numeric_cell(raw: &str) -> Option<f64> {
    let t = raw.trim();
    if t.is_empty() || t.contains('%') {
        return None;
    }
    let neg_paren = t.starts_with('(') && t.ends_with(')');
    let inner = if neg_paren { &t[1..t.len() - 1] } else { t };
    let cleaned: String = inner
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
    let t = s.trim();
    let low = t.to_ascii_lowercase();
    matches!(t, "합계" | "총계" | "소계" | "누계" | "평균" | "전체" | "계")
        || matches!(low.as_str(), "total" | "subtotal" | "grand total" | "sum" | "avg")
        || t.starts_with("합계(")
        || t.starts_with("총계(")
}

fn is_period_header(h: &str) -> bool {
    let low = h.to_ascii_lowercase();
    h.contains("연월")
        || h.contains("기준월")
        || h.contains("정산월")
        || h == "월"
        || h.contains("일자")
        || h.contains("날짜")
        || h.contains("기간")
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
        if ev.headers.is_empty() || ev.rows.is_empty() {
            continue;
        }

        // Orientation A: Horizontal Wide Table (>= 2 headers parse as YYYY-MM)
        let month_cols: Vec<(usize, String)> = ev
            .headers
            .iter()
            .enumerate()
            .filter_map(|(idx, h)| {
                if is_summary_or_total_label(h) {
                    return None;
                }
                let ms = extract_period_months(h);
                if ms.len() == 1 {
                    Some((idx, ms[0].clone()))
                } else {
                    None
                }
            })
            .collect();

        if month_cols.len() >= 2 {
            let label_col = (0..ev.headers.len())
                .find(|idx| !month_cols.iter().any(|(mc, _)| mc == idx))
                .unwrap_or(0);
            let table_ctx = format!("{} {} {}", ev.asset_title, ev.block_title, ev.location_label);
            let title_matches_topic = intent
                .target_topic
                .as_deref()
                .is_some_and(|tt| ev.topic_tags.iter().any(|t| t == tt) || classify_topics(&table_ctx).iter().any(|t| t == tt));
            let (mult, ulabel) = unit_multiplier(&table_ctx);

            for row in &ev.rows {
                let row_label = row.get(label_col).map(|s| s.trim()).unwrap_or("");
                if is_summary_or_total_label(row_label) {
                    continue;
                }
                let row_matches_kw = intent.keywords.is_empty()
                    || intent.keywords.iter().any(|k| row_label.contains(k));
                if !title_matches_topic && !row_matches_kw {
                    continue;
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
                            row_label.to_string()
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
                                location_label: ev.location_label.clone(),
                                source_system: ev.source_system.clone(),
                            });
                        }
                    }
                }
            }
            continue;
        }

        // Orientation B: Vertical Table (Period column + Metric column)
        let mut period_col: Option<usize> = ev.headers.iter().position(|h| is_period_header(h));
        if period_col.is_none() {
            for c_idx in 0..ev.headers.len() {
                let sample_hits = ev
                    .rows
                    .iter()
                    .take(10)
                    .filter(|r| {
                        r.get(c_idx)
                            .map(|v| !extract_period_months(v).is_empty())
                            .unwrap_or(false)
                    })
                    .count();
                if sample_hits > 0 && sample_hits * 2 >= ev.rows.len().min(10) {
                    period_col = Some(c_idx);
                    break;
                }
            }
        }
        let Some(p_col) = period_col else {
            continue;
        };

        let mut best_val_col: Option<(usize, i32)> = None;
        for (c_idx, h) in ev.headers.iter().enumerate() {
            if c_idx == p_col {
                continue;
            }
            let h_low = h.to_ascii_lowercase();
            if h.contains("건수") || h.contains("율") || h.contains('%') || h_low.contains("count") || h_low.contains("rate") {
                continue;
            }
            let num_hits = ev
                .rows
                .iter()
                .take(10)
                .filter(|r| r.get(c_idx).and_then(|v| parse_numeric_cell(v)).is_some())
                .count();
            if num_hits == 0 {
                continue;
            }
            let mut score = 1i32;
            for kw in &intent.keywords {
                if h.contains(kw) || h_low.contains(&kw.to_ascii_lowercase()) {
                    score += 10;
                }
            }
            if h.contains("금액") || h.contains("합계") || h.contains("원") || h.contains("료") || h.contains("비") || h.contains("매출") {
                score += 4;
            }
            if best_val_col.map(|(_, bs)| score > bs).unwrap_or(true) {
                best_val_col = Some((c_idx, score));
            }
        }
        let Some((v_col, _)) = best_val_col else {
            continue;
        };

        let label_col = (0..ev.headers.len()).find(|&idx| idx != p_col && idx != v_col);
        let unit_ctx = format!("{} {} {}", ev.headers[v_col], ev.block_title, ev.asset_title);
        let (mult, ulabel) = unit_multiplier(&unit_ctx);

        for row in &ev.rows {
            let p_raw = row.get(p_col).map(|s| s.trim()).unwrap_or("");
            if is_summary_or_total_label(p_raw) {
                continue;
            }
            let lbl_raw = label_col
                .and_then(|lc| row.get(lc))
                .map(|s| s.trim())
                .unwrap_or("");
            if is_summary_or_total_label(lbl_raw) {
                continue;
            }
            let ms = extract_period_months(p_raw);
            let Some(ym) = ms.first().cloned() else {
                continue;
            };
            if !intent.expected_months.is_empty() && !intent.expected_months.contains(&ym) {
                continue;
            }
            let raw_val = row.get(v_col).map(|s| s.trim()).unwrap_or("");
            if let Some(num) = parse_numeric_cell(raw_val) {
                let krw = (num * (mult as f64)).round() as i64;
                let item_lbl = if !lbl_raw.is_empty() {
                    lbl_raw.to_string()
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
                        location_label: ev.location_label.clone(),
                        source_system: ev.source_system.clone(),
                    });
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
}

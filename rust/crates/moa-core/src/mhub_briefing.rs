#![forbid(unsafe_code)]

use std::collections::{BTreeMap, HashSet};

use chrono::{FixedOffset, TimeZone, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::atlas_collector::scrub_inline_phi;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BriefingMessageInput {
    pub id: i64,
    pub room_id: String,
    pub room_name: String,
    pub sender: String,
    pub direction: String,
    pub msg_type: String,
    pub body: String,
    pub msg_ts: i64,
    pub attachments: Vec<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BriefingRoomInput {
    pub room_id: String,
    pub room_name: String,
    pub platform: String,
    pub source: String,
    pub member_count: i32,
    pub unread_count: i32,
    pub room_note: String,
    pub messages: Vec<BriefingMessageInput>,
}

/// Strictly company-visible, non-reference-archive asset slice from `public.atlas_assets`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GroundableAsset {
    pub public_id: String,
    pub source_system: String,
    pub external_id: String,
    pub external_url: String,
    pub folder_trail: String,
    pub title: String,
    pub summary: String,
    pub dept_code: String,
    pub plain_excerpt: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EvidenceCitation {
    pub asset_public_id: String,
    pub title: String,
    pub source_system: String,
    pub source_label: String,
    pub dept_code: String,
    pub open_url: String,
    pub external_url: String,
    pub snippet: String,
    pub match_reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BriefingKpi {
    pub pending_decisions: usize,
    pub overdue_decisions: usize,
    pub upcoming_schedules: usize,
    pub active_rooms: usize,
    pub linked_sources: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DecisionItem {
    pub id: String,
    pub room_id: String,
    pub room_name: String,
    pub source_msg_id: i64,
    pub seen_ts: i64,
    pub sender: String,
    pub seen_at_kst: String,
    pub status: String, // "overdue" | "pending" | "confirmed" | "resolved"
    pub title: String,
    pub summary: String,
    pub sub_items: Vec<String>,
    pub recommendation: String,
    pub options_brief: String,
    pub deadline_text: String,
    pub deadline_short: String,
    pub total_amount_label: String,
    pub amounts: Vec<String>,
    pub repeat_count: usize,
    pub missing_info: Vec<String>,
    pub confirmed_note: String,
    pub citations: Vec<EvidenceCitation>,
    pub ceo_brief_draft: String,
    pub staff_followup_draft: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScheduleItem {
    pub id: String,
    pub room_id: String,
    pub room_name: String,
    pub source_msg_id: i64,
    pub sender: String,
    pub title: String,
    pub when_text: String,
    pub when_short: String,
    pub event_ymd: String,
    pub location: String,
    pub attendees: String,
    pub summary: String,
    pub citations: Vec<EvidenceCitation>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MarketingSignal {
    pub kind: String, // "ranking" | "ad_spend" | "directive"
    pub room_id: String,
    pub room_name: String,
    pub source_msg_id: i64,
    pub time_kst: String,
    pub title: String,
    pub detail: String,
    pub short_line: String,
    pub status_tone: String, // "good" | "warn" | "info"
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WatchItem {
    pub room_id: String,
    pub room_name: String,
    pub source_msg_id: i64,
    pub sender: String,
    pub time_kst: String,
    pub title: String,
    pub detail: String,
    pub citations: Vec<EvidenceCitation>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RoomHighlight {
    pub kind: String, // "결정" | "일정" | "지시" | "지표" | "현황" | "컨펌됨" | "정리됨"
    pub text: String,
    pub time_kst: String,
    pub source_msg_id: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RoomBriefingCard {
    pub room_id: String,
    pub room_name: String,
    pub platform: String,
    pub member_count: i32,
    pub unread_count: i32,
    pub message_count: usize,
    pub last_activity_kst: String,
    pub status_level: String, // "action" | "watch" | "calm"
    pub status_label: String,
    pub one_liner: String,
    pub highlights: Vec<RoomHighlight>,
    pub citations: Vec<EvidenceCitation>,
    pub report_supplement_draft: String,
    pub staff_followup_draft: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExecutiveBriefingPayload {
    pub generated_at_kst: String,
    pub favorite_room_count: usize,
    pub total_messages_analyzed: usize,
    pub ai_mode: String,
    pub ai_model: String,
    pub headline: String,
    pub kpi: BriefingKpi,
    pub decisions: Vec<DecisionItem>,
    pub schedules: Vec<ScheduleItem>,
    pub marketing_signals: Vec<MarketingSignal>,
    pub watch_items: Vec<WatchItem>,
    pub room_summaries: Vec<RoomBriefingCard>,
    pub all_citations: Vec<EvidenceCitation>,
    pub ceo_digest_text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MessageCopilotResult {
    pub msg_id: i64,
    pub room_id: String,
    pub room_name: String,
    pub sender: String,
    pub time_kst: String,
    pub ai_mode: String,
    pub plain_translation: String,
    pub detected_facts: Vec<String>,
    pub missing_info: Vec<String>,
    pub expected_ceo_questions: Vec<String>,
    pub citations: Vec<EvidenceCitation>,
    pub report_supplement_draft: String,
    pub staff_followup_draft: String,
}

const DOMAIN_ANCHORS: &[&str] = &[
    "상표",
    "marth",
    "필리핀",
    "인도",
    "태국",
    "영국",
    "지급일",
    "기공료",
    "2611",
    "제로랩",
    "장기근속",
    "포상금",
    "상계",
    "의료기기",
    "1등급",
    "허가",
    "행정사",
    "메디행정사",
    "연구전담",
    "연구전담부서",
    "연구전담요원",
    "벤처",
    "벤처기업",
    "하스",
    "돈패닉",
    "poc",
    "바비톡",
    "강남언니",
    "덴트웹",
    "캘린더",
    "홈페이지",
    "카페24",
    "호스팅",
    "바우처",
    "수출바우처",
    "커넥트웰",
    "이중정산",
    "연예인",
    "바이럴",
    "컨텐츠",
    "제로네이트",
    "블루핀",
    "특허",
    "인수인계",
    "마드리드",
    "창업도약",
    "물품공급",
    "협약서",
    "진료일정",
    "데이터회의",
    "노션",
    "게스트",
];

const STOPWORDS: &[&str] = &[
    "대표님",
    "안녕하세요",
    "감사합니다",
    "부탁드립니다",
    "전달드립니다",
    "안내드립니다",
    "보고드립니다",
    "공유드립니다",
    "진행상황",
    "보고",
    "완료",
    "현황",
    "현재",
    "없음",
    "현시점",
    "관련",
    "준비",
    "검토",
    "공유",
    "확인",
    "이상",
    "드립니다",
    "시간",
    "되실때",
    "내용",
    "부분",
    "추가",
    "바로",
    "수정",
    "반영",
    "진행",
    "오늘",
    "금일",
    "차주",
    "우리",
    "저희",
    "있습니다",
    "입니다",
    "하겠습니다",
    "알겠습니다",
    "확인해보겠습니다",
    "시스템",
    "알림",
    "사진",
    "이모티콘",
    "결정",
    "요청",
    "컨펌",
    "의결",
    "리마인드",
    "마감일",
    "희망",
    "최종",
    "의사결정",
    "긴급도",
    "중요도",
    "전략기획팀",
    "일정",
    "미팅",
    "참석자",
    "장소",
    "일시",
];

fn format_kst_short(ts: i64) -> String {
    let Some(kst) = FixedOffset::east_opt(9 * 3600) else {
        return String::new();
    };
    let dt = if ts > 0 {
        kst.timestamp_opt(ts, 0)
            .single()
            .unwrap_or_else(|| Utc::now().with_timezone(&kst))
    } else {
        Utc::now().with_timezone(&kst)
    };
    dt.format("%m/%d %H:%M").to_string()
}

fn format_kst_full_now() -> String {
    let Some(kst) = FixedOffset::east_opt(9 * 3600) else {
        return Utc::now().to_rfc3339();
    };
    Utc::now()
        .with_timezone(&kst)
        .format("%Y-%m-%d %H:%M KST")
        .to_string()
}

fn format_kst_date_kor(ts: i64) -> String {
    let Some(kst) = FixedOffset::east_opt(9 * 3600) else {
        return String::new();
    };
    let dt = if ts > 0 {
        kst.timestamp_opt(ts, 0)
            .single()
            .unwrap_or_else(|| Utc::now().with_timezone(&kst))
    } else {
        Utc::now().with_timezone(&kst)
    };
    use chrono::Datelike;
    let wd = match dt.weekday() {
        chrono::Weekday::Mon => "월",
        chrono::Weekday::Tue => "화",
        chrono::Weekday::Wed => "수",
        chrono::Weekday::Thu => "목",
        chrono::Weekday::Fri => "금",
        chrono::Weekday::Sat => "토",
        chrono::Weekday::Sun => "일",
    };
    format!("{}/{}({})", dt.month(), dt.day(), wd)
}

fn format_kst_ymd(ts: i64) -> String {
    let Some(kst) = FixedOffset::east_opt(9 * 3600) else {
        return String::new();
    };
    let dt = if ts > 0 {
        kst.timestamp_opt(ts, 0)
            .single()
            .unwrap_or_else(|| Utc::now().with_timezone(&kst))
    } else {
        Utc::now().with_timezone(&kst)
    };
    dt.format("%Y-%m-%d").to_string()
}

fn short_room_tag(room_name: &str) -> String {
    let r = room_name.trim();
    if r.contains("전략기획") {
        "전략기획".to_string()
    } else if r.contains("브랜드 마케팅") {
        "마케팅".to_string()
    } else if r.contains("홈페이지") {
        "홈페이지".to_string()
    } else if r.contains("AI POC") {
        "AI PoC".to_string()
    } else {
        r.chars().take(12).collect()
    }
}

fn clean_hex_32(raw: &str) -> Option<String> {
    let hex: String = raw
        .chars()
        .filter(|c| c.is_ascii_hexdigit())
        .map(|c| c.to_ascii_lowercase())
        .collect();
    if hex.len() == 32 {
        Some(hex)
    } else {
        None
    }
}

/// Extracts 32-char lowercase Notion hex IDs from Notion URLs embedded in text or attachments.
pub fn extract_notion_hex_ids(text: &str, attachments: &[Value]) -> Vec<String> {
    let mut urls = Vec::new();
    for tok in text.split_whitespace() {
        let t = tok.trim_matches(|c: char| matches!(c, '(' | ')' | '<' | '>' | '"' | '\'' | ','));
        if t.contains("notion.so") || t.contains("notion.com") {
            urls.push(t.to_string());
        }
    }
    for a in attachments {
        if let Some(u) = a.get("url").and_then(|v| v.as_str()) {
            if u.contains("notion.so") || u.contains("notion.com") {
                urls.push(u.to_string());
            }
        }
    }
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for u in urls {
        let path_part = u.split('?').next().unwrap_or(&u);
        for seg in path_part.split(&['/', '-'][..]) {
            if let Some(h) = clean_hex_32(seg) {
                if seen.insert(h.clone()) {
                    out.push(h);
                }
            }
        }
        let bytes = path_part.as_bytes();
        if bytes.len() >= 32 {
            for i in 0..=bytes.len() - 32 {
                if bytes[i..i + 32].iter().all(|b| b.is_ascii_hexdigit()) {
                    let h = path_part[i..i + 32].to_ascii_lowercase();
                    if seen.insert(h.clone()) {
                        out.push(h);
                    }
                }
            }
        }
    }
    out
}

fn tokenize_query(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let cleaned: String = text
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || ('\u{AC00}'..='\u{D7A3}').contains(&c) {
                c.to_ascii_lowercase()
            } else {
                ' '
            }
        })
        .collect();
    for raw in cleaned.split_whitespace() {
        let w = raw.trim();
        if w.chars().count() < 2 {
            continue;
        }
        if w.chars().all(|c| c.is_ascii_digit()) && w.len() < 4 {
            continue;
        }
        if STOPWORDS.contains(&w) {
            continue;
        }
        if seen.insert(w.to_string()) {
            out.push(w.to_string());
        }
    }
    out
}

fn source_label_for(src: &str) -> &'static str {
    match src {
        "notion_page" => "노션",
        "notion_db" => "노션 DB",
        "google_sheets" => "구글 시트",
        "google_slides" => "구글 슬라이드",
        "google_drive" => "구글 드라이브",
        "bigquery" => "BigQuery",
        "looker_studio" => "Looker",
        "kakao_export" => "메신저 기록",
        _ => "사내 문서",
    }
}

fn resolved_external_url(asset: &GroundableAsset) -> String {
    let u = asset.external_url.trim();
    if u.starts_with("https://") || u.starts_with("http://") {
        return u.to_string();
    }
    if asset.source_system.starts_with("notion") {
        if let Some(hex) = clean_hex_32(&asset.external_id) {
            return format!("https://www.notion.so/{hex}");
        }
    }
    String::new()
}

fn build_snippet(asset: &GroundableAsset) -> String {
    let raw = if !asset.summary.trim().is_empty() {
        asset.summary.trim()
    } else {
        asset.plain_excerpt.trim()
    };
    let clean = scrub_inline_phi(raw).replace('\n', " ");
    let compact: String = clean.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut s: String = compact.chars().take(130).collect();
    if compact.chars().count() > 130 {
        s.push('…');
    }
    s
}

fn is_pure_date_title(title: &str) -> bool {
    let t = title.trim();
    (t.len() == 6 || t.len() == 8) && t.bytes().all(|b| b.is_ascii_digit())
}

/// Ground a text query (and optional embedded Notion URLs) against company-visible Atlas assets.
pub fn match_company_citations(
    query_text: &str,
    attachments: &[Value],
    assets: &[GroundableAsset],
    is_decision_query: bool,
    max_items: usize,
) -> Vec<EvidenceCitation> {
    if assets.is_empty() {
        return Vec::new();
    }
    let query_lower = query_text.to_ascii_lowercase();
    let notion_ids: HashSet<String> = extract_notion_hex_ids(query_text, attachments)
        .into_iter()
        .collect();
    let tokens = tokenize_query(query_text);
    let active_anchors: Vec<&str> = DOMAIN_ANCHORS
        .iter()
        .copied()
        .filter(|a| query_lower.contains(a))
        .collect();

    let mut scored: Vec<(i32, String, &GroundableAsset)> = Vec::new();
    for asset in assets {
        let mut score = 0i32;
        let mut reasons: Vec<String> = Vec::new();

        if let Some(a_hex) = clean_hex_32(&asset.external_id) {
            if notion_ids.contains(&a_hex) {
                score += 120;
                reasons.push("노션 링크 직접 일치".to_string());
            }
        }

        let title_l = asset.title.to_ascii_lowercase();
        let trail_l = asset.folder_trail.to_ascii_lowercase();
        let body_l = format!(
            "{} {}",
            asset.summary.to_ascii_lowercase(),
            asset.plain_excerpt.to_ascii_lowercase()
        );

        let mut matched_anchors: Vec<&str> = Vec::new();
        for &anc in &active_anchors {
            if title_l.contains(anc) {
                score += 20;
                matched_anchors.push(anc);
            } else if body_l.contains(anc) {
                score += 7;
                matched_anchors.push(anc);
            }
        }

        let mut matched_toks = 0usize;
        for tok in &tokens {
            if title_l.contains(tok.as_str()) {
                score += 11;
                matched_toks += 1;
            } else if trail_l.contains(tok.as_str()) {
                score += 5;
                matched_toks += 1;
            } else if body_l.contains(tok.as_str()) {
                score += 3;
                matched_toks += 1;
            }
        }

        if is_decision_query
            && (asset.title.contains("[결정 요청]") || asset.title.contains("결정 요청"))
            && score >= 14
        {
            score += 16;
        }
        if asset.source_system == "google_sheets"
            && (query_lower.contains("기공료") || query_lower.contains("2611"))
            && title_l.contains("기공료")
        {
            score += 24;
        }
        if is_pure_date_title(&asset.title) && score < 100 {
            score -= 14;
        }

        if score >= 20 {
            if reasons.is_empty() {
                if !matched_anchors.is_empty() {
                    let preview: Vec<&str> = matched_anchors.into_iter().take(3).collect();
                    reasons.push(format!("핵심 주제 일치 ({})", preview.join("·")));
                } else if matched_toks > 0 {
                    reasons.push(format!("키워드 {matched_toks}개 일치"));
                }
            }
            scored.push((score, reasons.join(" · "), asset));
        }
    }

    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.2.title.cmp(&b.2.title)));

    let mut out = Vec::new();
    let mut seen_titles = HashSet::new();
    for (_sc, reason, asset) in scored {
        let key = asset.title.trim().to_ascii_lowercase();
        if !seen_titles.insert(key) {
            continue;
        }
        out.push(EvidenceCitation {
            asset_public_id: asset.public_id.clone(),
            title: asset.title.clone(),
            source_system: asset.source_system.clone(),
            source_label: source_label_for(&asset.source_system).to_string(),
            dept_code: asset.dept_code.clone(),
            open_url: format!("/atlas/?asset={}", asset.public_id),
            external_url: resolved_external_url(asset),
            snippet: build_snippet(asset),
            match_reason: reason,
        });
        if out.len() >= max_items {
            break;
        }
    }
    out
}

/// Extracts Korean currency amounts like `3,375,966원`, `333,250원`, `200만원`.
pub fn extract_krw_amounts(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0usize;
    while i < chars.len() {
        if chars[i].is_ascii_digit() {
            let start = i;
            while i < chars.len()
                && (chars[i].is_ascii_digit() || chars[i] == ',' || chars[i] == '.')
            {
                i += 1;
            }
            let num_str: String = chars[start..i].iter().collect();
            let rest: String = chars[i..chars.len().min(i + 3)].iter().collect();
            let unit = if rest.starts_with("억원") {
                "억원"
            } else if rest.starts_with("만원") {
                "만원"
            } else if rest.starts_with("천원") {
                "천원"
            } else if rest.starts_with('원') {
                "원"
            } else {
                ""
            };
            if !unit.is_empty() && num_str.chars().any(|c| c.is_ascii_digit()) {
                let candidate = format!("{num_str}{unit}");
                if seen.insert(candidate.clone()) {
                    out.push(candidate);
                }
            }
        } else {
            i += 1;
        }
    }
    out
}

fn parse_krw_to_won(amt: &str) -> Option<i64> {
    let s = amt.trim().replace(',', "");
    if let Some(v) = s.strip_suffix("억원") {
        return v.parse::<f64>().ok().map(|f| (f * 100_000_000.0).round() as i64);
    }
    if let Some(v) = s.strip_suffix("만원") {
        return v.parse::<f64>().ok().map(|f| (f * 10_000.0).round() as i64);
    }
    if let Some(v) = s.strip_suffix("천원") {
        return v.parse::<f64>().ok().map(|f| (f * 1_000.0).round() as i64);
    }
    if let Some(v) = s.strip_suffix('원') {
        return v.parse::<i64>().ok();
    }
    None
}

fn format_won_compact(won: i64) -> String {
    if won >= 100_000_000 {
        format!("{:.1}억원", won as f64 / 100_000_000.0)
    } else if won >= 1_000_000 {
        format!("{}만원", (won as f64 / 10_000.0).round() as i64)
    } else if won >= 10_000 {
        let man = won as f64 / 10_000.0;
        if (man - man.round()).abs() < 0.05 {
            format!("{}만원", man.round() as i64)
        } else {
            format!("{:.1}만원", man)
        }
    } else {
        format!("{won}원")
    }
}

fn extract_deadline_line(text: &str) -> String {
    for line in text.lines() {
        let l = line.trim();
        if l.contains("가장 빠른 희망 의사결정 마감일")
            || l.contains("희망 의사결정 마감일")
            || l.contains("최종 의사결정 마감일")
            || l.contains("마감일:")
            || l.starts_with("■ 일시")
            || l.starts_with("- 일정")
        {
            return l.chars().take(80).collect();
        }
    }
    String::new()
}

fn parse_ymd_from_text(text: &str) -> Option<String> {
    // Handles 2026/12/27, 2027-01-04, 2027년 1월 4일
    let bytes = text.as_bytes();
    if bytes.len() >= 8 {
        for i in 0..=bytes.len() - 8 {
            if bytes[i..i + 4].iter().all(u8::is_ascii_digit)
                && matches!(bytes[i + 4], b'/' | b'-' | b'.')
            {
                let year: i32 = text[i..i + 4].parse().ok()?;
                if !(2024..=2030).contains(&year) {
                    continue;
                }
                let rest = &text[i + 5..];
                let mut parts = rest.split(|c: char| !c.is_ascii_digit());
                if let (Some(ms), Some(ds)) = (parts.next(), parts.next()) {
                    if let (Ok(m), Ok(d)) = (ms.parse::<u32>(), ds.parse::<u32>()) {
                        if (1..=12).contains(&m) && (1..=31).contains(&d) {
                            return Some(format!("{year:04}-{m:02}-{d:02}"));
                        }
                    }
                }
            }
        }
    }
    // Korean date: "2027년 1월 4일"
    if let Some(pos) = text.find("년") {
        if pos >= 4 {
            let y_slice = &text[pos - 4..pos];
            if y_slice.bytes().all(|b| b.is_ascii_digit()) {
                let year: i32 = y_slice.parse().ok()?;
                let after_y = &text[pos + "년".len()..];
                let mut nums = after_y
                    .split(|c: char| !c.is_ascii_digit())
                    .filter(|s| !s.is_empty());
                if let (Some(ms), Some(ds)) = (nums.next(), nums.next()) {
                    if let (Ok(m), Ok(d)) = (ms.parse::<u32>(), ds.parse::<u32>()) {
                        if (1..=12).contains(&m) && (1..=31).contains(&d) {
                            return Some(format!("{year:04}-{m:02}-{d:02}"));
                        }
                    }
                }
            }
        }
    }
    None
}

fn short_date_from_line(line: &str) -> String {
    let val = line
        .split_once(':')
        .map(|(_, r)| r.trim())
        .unwrap_or(line.trim());
    val.replace("2026/", "")
        .replace("2027/", "")
        .replace("2027년 ", "")
        .replace("2026년 ", "")
        .chars()
        .take(32)
        .collect()
}

#[derive(Default)]
struct ParsedDecisionCard {
    title: String,
    sub_items: Vec<String>,
    recommendation: String,
    options_brief: String,
    hope_deadline: String,
    final_deadline: String,
    headline_amounts: Vec<String>,
    total_won: i64,
}

/// Cleanly parses the company's structured `🔴 [결정 요청]` format (sub-items, A/B options, 권고, deadlines).
fn parse_structured_decision_card(body: &str) -> ParsedDecisionCard {
    let mut out = ParsedDecisionCard::default();
    let mut opts: Vec<String> = Vec::new();
    let mut recs: Vec<String> = Vec::new();
    let mut cur_sub = String::new();
    let mut cur_sub_amt = String::new();

    let flush_sub = |sub: &mut String, amt: &mut String, list: &mut Vec<String>, total: &mut i64| {
        if !sub.is_empty() {
            let label = if !amt.is_empty() {
                if let Some(w) = parse_krw_to_won(amt) {
                    *total += w;
                    format!("{} ({})", sub, format_won_compact(w))
                } else {
                    format!("{} ({})", sub, amt)
                }
            } else {
                sub.clone()
            };
            list.push(label);
        }
        sub.clear();
        amt.clear();
    };

    for raw in body.lines() {
        let l = raw.trim();
        if l.is_empty() || l.starts_with("──") {
            continue;
        }
        // Main title line: prefer `🔴 [결정 요청] ...` over `@J.1 ...` greeting!
        if out.title.is_empty() && (l.contains("🔴 [결정 요청]") || l.contains("[결정 요청]")) {
            out.title = l
                .replace("🔴 [결정 요청]", "")
                .replace("[결정 요청]", "")
                .replace("🔴", "")
                .trim()
                .chars()
                .take(64)
                .collect();
            continue;
        }
        // Sub-item header: `🔴 1. 필리핀 MARTH 상표 출원·등록비용 지급일`
        if l.starts_with("🔴 1.")
            || l.starts_with("🔴 2.")
            || l.starts_with("🔴 3.")
            || l.starts_with("1.🔴")
            || l.starts_with("2.🔴")
        {
            flush_sub(&mut cur_sub, &mut cur_sub_amt, &mut out.sub_items, &mut out.total_won);
            let cleaned = l
                .replace("🔴", "")
                .trim()
                .trim_start_matches(|c: char| c.is_ascii_digit() || c == '.' || c == ' ')
                .trim()
                .replace(" 출원·등록비용 지급일", "")
                .replace(" 등록비용 지급일", "")
                .replace(" 수정 영상", " 수정본")
                .chars()
                .take(40)
                .collect();
            cur_sub = cleaned;
            continue;
        }
        if l.starts_with("가장 빠른 희망 의사결정 마감일") || (out.hope_deadline.is_empty() && l.starts_with("희망 의사결정 마감일")) {
            out.hope_deadline = short_date_from_line(l);
            continue;
        }
        if out.final_deadline.is_empty() && l.starts_with("최종 의사결정 마감일") {
            out.final_deadline = short_date_from_line(l);
            continue;
        }
        if l.starts_with("A안.") || l.starts_with("B안.") || l.starts_with("C안.") {
            // Capture sub-item primary amount from A안 line (once per sub-item!)
            if !cur_sub.is_empty() && cur_sub_amt.is_empty() {
                if let Some(first_a) = extract_krw_amounts(l).into_iter().next() {
                    cur_sub_amt = first_a.clone();
                    if !out.headline_amounts.contains(&first_a) {
                        out.headline_amounts.push(first_a);
                    }
                }
            }
            let short_opt: String = l
                .split('—')
                .next()
                .unwrap_or(l)
                .trim()
                .replace("2027/", "")
                .replace("2026/", "")
                .chars()
                .take(30)
                .collect();
            if opts.len() < 3 && !opts.contains(&short_opt) {
                opts.push(short_opt);
            }
            continue;
        }
        if l.starts_with("권고:") {
            let rec_clean: String = l
                .trim_start_matches("권고:")
                .trim()
                .chars()
                .take(72)
                .collect();
            if !rec_clean.is_empty() && !recs.contains(&rec_clean) {
                recs.push(rec_clean);
            }
        }
    }
    flush_sub(&mut cur_sub, &mut cur_sub_amt, &mut out.sub_items, &mut out.total_won);

    if out.title.is_empty() {
        out.title = body
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty() && !l.starts_with("http") && !l.starts_with('@'))
            .or_else(|| body.lines().map(str::trim).find(|l| !l.is_empty()))
            .unwrap_or("결정 요청")
            .replace("🔴", "")
            .trim()
            .chars()
            .take(64)
            .collect();
    }
    if !recs.is_empty() {
        let find_opt_label = |prefix: &str| -> Option<String> {
            opts.iter()
                .find(|o| o.starts_with(prefix))
                .map(|o| {
                    o.trim_start_matches(prefix)
                        .trim_start_matches('.')
                        .trim()
                        .to_string()
                })
                .filter(|s| !s.is_empty())
        };
        if recs.len() > 1 && recs.iter().all(|r| r.starts_with("B안")) {
            let opt_txt = find_opt_label("B안").unwrap_or_else(|| "일괄 진행".to_string());
            out.recommendation = format!("모두 B안 ({opt_txt})");
        } else if recs.len() > 1 && recs.iter().all(|r| r.starts_with("A안")) {
            let opt_txt = find_opt_label("A안").unwrap_or_else(|| "그대로 진행".to_string());
            out.recommendation = format!("모두 A안 ({opt_txt})");
        } else {
            let r0 = &recs[0];
            if r0.starts_with("A안") {
                if let Some(opt_txt) = find_opt_label("A안") {
                    out.recommendation = format!("A안 ({opt_txt})");
                } else {
                    out.recommendation = r0.chars().take(30).collect();
                }
            } else if r0.starts_with("B안") {
                if let Some(opt_txt) = find_opt_label("B안") {
                    out.recommendation = format!("B안 ({opt_txt})");
                } else {
                    out.recommendation = r0.chars().take(30).collect();
                }
            } else {
                out.recommendation = r0.chars().take(32).collect();
            }
        }
    }
    if !opts.is_empty() {
        out.options_brief = opts.join(" / ");
    }
    out
}

fn is_ceo_sender(sender: &str) -> bool {
    let s = sender.trim();
    s == "J.1" || s == "워니" || s.contains("서재원") || s.contains("대표")
}

fn is_confirmation_reply(body: &str) -> bool {
    let b = body.trim();
    b.contains("컨펌 완료")
        || b.contains("모두 컨펌")
        || b.contains("승인합니다")
        || b.contains("승인 완료")
        || b.contains("확인해보겠습니다")
        || b.contains("그렇게 진행")
        || b.contains("진행하세요")
        || b.contains("진행해주세요")
}

fn normalize_topic_key(title: &str) -> String {
    let mut s = title.trim().to_ascii_lowercase();
    for strip in [
        "🔴",
        "[결정 요청]",
        "결정 요청",
        "1.",
        "2.",
        "3.",
        "-",
        "·",
        "•",
    ] {
        s = s.replace(strip, " ");
    }
    let words: Vec<&str> = s
        .split_whitespace()
        .filter(|w| !matches!(*w, "건" | "요청" | "보고"))
        .take(5)
        .collect();
    words.join("_")
}

fn is_empty_report_line(line: &str) -> bool {
    let t = line
        .trim()
        .trim_start_matches(&['-', '·', '•', '*'][..])
        .trim();
    t.is_empty()
        || t == "현재 없음"
        || t == "현시점 없음"
        || t == "없음"
        || t == "-이상-"
        || t == "이상"
}

fn parse_daily_report_sections(body: &str) -> (Vec<String>, Vec<String>, Vec<String>) {
    let mut decisions = Vec::new();
    let mut done = Vec::new();
    let mut status = Vec::new();
    let mut mode = "";
    for raw in body.lines() {
        let l = raw.trim();
        if l.is_empty() {
            continue;
        }
        if l.contains("결정 요청") && (l.contains('🔴') || l.starts_with('[')) {
            mode = "decision";
            continue;
        }
        if l.contains("완료 보고") && l.contains('🟢') {
            mode = "done";
            continue;
        }
        if l.contains("현황 보고") && l.contains('🔵') {
            mode = "status";
            continue;
        }
        if l.starts_with("-이상") || l == "이상" {
            mode = "";
            continue;
        }
        let cleaned = l
            .trim_start_matches(&['-', '·', '•', '*'][..])
            .trim()
            .to_string();
        if is_empty_report_line(&cleaned) {
            continue;
        }
        match mode {
            "decision" => decisions.push(cleaned),
            "done" => done.push(cleaned),
            "status" => status.push(cleaned),
            _ => {}
        }
    }
    (decisions, done, status)
}

fn is_rank_report(body: &str) -> bool {
    body.contains("바비톡 상품 노출 순위")
        || body.contains("강남언니 순위")
        || (body.contains("제로네이트 ZERO") && body.contains("오가닉"))
}

fn compress_rank_report(body: &str) -> (String, String) {
    let mut sections: Vec<String> = Vec::new();
    let mut hero_parts: Vec<String> = Vec::new();
    let mut platform = "";
    let mut product = String::new();
    let mut first_rank = String::new();
    let mut last_rank = String::new();

    let flush = |plat: &str,
                 prod: &mut String,
                 first: &mut String,
                 last: &mut String,
                 out: &mut Vec<String>,
                 hero: &mut Vec<String>| {
        if !prod.is_empty() && !last.is_empty() {
            let short_prod = prod
                .replace("제로네이트 ", "")
                .replace("제로네이트", "")
                .trim()
                .to_string();
            let trend = if !first.is_empty() && first != last {
                format!("{first}→{last}")
            } else {
                last.clone()
            };
            let p_prefix = if plat.is_empty() { "" } else { plat };
            out.push(format!("{p_prefix}{short_prod} {trend}"));
            if short_prod.eq_ignore_ascii_case("ZERO") {
                let p_clean = plat.trim_matches(&['[', ']', ' '][..]);
                hero.push(format!("{p_clean} ZERO {last}"));
            }
        }
        prod.clear();
        first.clear();
        last.clear();
    };

    for raw in body.lines() {
        let l = raw.trim();
        if l.contains("바비톡") {
            flush(platform, &mut product, &mut first_rank, &mut last_rank, &mut sections, &mut hero_parts);
            platform = "[바비톡] ";
            continue;
        }
        if l.contains("강남언니") {
            flush(platform, &mut product, &mut first_rank, &mut last_rank, &mut sections, &mut hero_parts);
            platform = "[강남언니] ";
            continue;
        }
        if (l.starts_with("1.") || l.starts_with("2.") || l.starts_with("3.") || l.starts_with("4."))
            && l.contains("제로네이트")
        {
            flush(platform, &mut product, &mut first_rank, &mut last_rank, &mut sections, &mut hero_parts);
            product = l
                .split_once('.')
                .map(|x| x.1.trim().to_string())
                .unwrap_or_else(|| l.to_string());
            continue;
        }
        if l.contains("위") && l.contains(':') {
            if let Some((_, rhs)) = l.split_once('-') {
                let rank_txt = rhs.trim().to_string();
                if first_rank.is_empty() {
                    first_rank = rank_txt.clone();
                }
                last_rank = rank_txt;
            }
        }
    }
    flush(platform, &mut product, &mut first_rank, &mut last_rank, &mut sections, &mut hero_parts);
    let full = if sections.is_empty() {
        "바비톡 · 강남언니 상품 노출 순위 정기 보고".to_string()
    } else {
        sections.into_iter().take(6).collect::<Vec<_>>().join(" · ")
    };
    let short = if hero_parts.is_empty() {
        full.chars().take(60).collect()
    } else {
        hero_parts.join(" / ")
    };
    (full, short)
}

fn is_system_noise(body: &str) -> bool {
    let b = body.trim();
    b.is_empty()
        || b == "[시스템 알림]"
        || b == "[사진]"
        || b == "[이모티콘]"
        || b.starts_with("[시스템]")
        || b.chars().count() <= 4
}

fn build_decision_drafts(
    room_name: &str,
    sender: &str,
    title: &str,
    sub_items: &[String],
    recommendation: &str,
    options_brief: &str,
    deadline_short: &str,
    total_amount_label: &str,
    missing: &[String],
    citations: &[EvidenceCitation],
) -> (String, String) {
    let mut lines = vec![format!(
        "{} ({}{})",
        title,
        if total_amount_label.is_empty() {
            String::new()
        } else {
            format!("{total_amount_label} · ")
        },
        short_room_tag(room_name)
    )];
    if !sub_items.is_empty() {
        lines.push(format!("· 구성: {}", sub_items.join(" / ")));
    }
    if !recommendation.is_empty() {
        lines.push(format!("· 권고: {recommendation}"));
    } else if !options_brief.is_empty() {
        lines.push(format!("· 선택: {options_brief}"));
    }
    if !deadline_short.is_empty() {
        lines.push(format!("· 마감: {deadline_short}"));
    }
    if let Some(c) = citations.first() {
        if !c.external_url.is_empty() {
            lines.push(format!("· 노션: {}", c.external_url));
        } else {
            lines.push(format!("· 근거: {}", c.title));
        }
    }
    let ceo_brief = lines.join("\n");

    let ask_items = if missing.is_empty() {
        "최종 추천안(A/B안)과 희망 마감일".to_string()
    } else {
        missing.join(", ")
    };
    let staff_followup = format!(
        "{sender}님, '{title}' 건 대표님 공유 전 확인 부탁드립니다.\n아래 항목을 한 줄로 보강해 주시면 바로 정리해 올리겠습니다.\n- 확인 필요: {ask_items}"
    );
    (ceo_brief, staff_followup)
}

/// Core deterministic real-time briefing builder (0 KRW, Chief-of-Staff grade, company-only citations).
pub fn build_executive_briefing_deterministic(
    rooms: &[BriefingRoomInput],
    assets: &[GroundableAsset],
) -> ExecutiveBriefingPayload {
    let mut total_messages = 0usize;
    let mut all_decisions_map: BTreeMap<String, DecisionItem> = BTreeMap::new();
    let mut schedules: Vec<ScheduleItem> = Vec::new();
    let mut seen_schedule_keys: HashSet<String> = HashSet::new();
    let mut marketing_signals: Vec<MarketingSignal> = Vec::new();
    let mut watch_items: Vec<WatchItem> = Vec::new();
    let mut seen_watch_keys: HashSet<String> = HashSet::new();
    let mut room_summaries: Vec<RoomBriefingCard> = Vec::new();
    let mut all_citations_map: BTreeMap<String, EvidenceCitation> = BTreeMap::new();

    let max_ts = rooms
        .iter()
        .flat_map(|r| r.messages.iter().map(|m| m.msg_ts))
        .max()
        .unwrap_or_else(|| Utc::now().timestamp());
    let anchor_ymd = format_kst_ymd(max_ts);
    let anchor_date_kor = format_kst_date_kor(max_ts);

    for room in rooms {
        total_messages += room.messages.len();
        let mut msgs = room.messages.clone();
        msgs.sort_by_key(|m| (m.msg_ts, m.id));

        let last_activity_kst = msgs
            .last()
            .map(|m| format_kst_short(m.msg_ts))
            .unwrap_or_else(|| "-".to_string());

        // Pre-scan latest daily report in this room so decisions dropped from the latest daily report are marked resolved!
        let mut latest_daily_report_idx: Option<usize> = None;
        let mut latest_daily_report_ts: i64 = 0;
        let mut latest_daily_dec_keys: HashSet<String> = HashSet::new();
        for (idx, m) in msgs.iter().enumerate() {
            if m.body.contains("진행상황 보고") && m.body.contains("현황 보고") {
                latest_daily_report_idx = Some(idx);
                latest_daily_report_ts = m.msg_ts;
                let (decs, _, _) = parse_daily_report_sections(&m.body);
                latest_daily_dec_keys = decs.iter().map(|d| normalize_topic_key(d)).collect();
            }
        }

        let mut room_highlights: Vec<RoomHighlight> = Vec::new();
        let mut room_citations_map: BTreeMap<String, EvidenceCitation> = BTreeMap::new();
        let mut room_pending_decisions = 0usize;
        let mut room_has_schedule = false;
        let mut latest_rank_by_day: BTreeMap<String, &BriefingMessageInput> = BTreeMap::new();

        for (idx, m) in msgs.iter().enumerate() {
            let safe_body = scrub_inline_phi(&m.body);
            if is_system_noise(&safe_body) {
                continue;
            }
            if is_rank_report(&safe_body) {
                let day = format_kst_ymd(m.msg_ts);
                latest_rank_by_day.insert(day, m);
                continue;
            }

            let later_ceo_confirm = msgs[idx + 1..].iter().find(|later| {
                (is_ceo_sender(&later.sender) || later.direction == "outbound")
                    && is_confirmation_reply(&later.body)
                    && (later.msg_ts - m.msg_ts).abs() <= 48 * 3600
            });

            let is_daily_report = safe_body.contains("진행상황 보고");
            let is_standalone_decision = safe_body.contains("🔴 [결정 요청]")
                || (safe_body.contains("결정 요청") && !is_daily_report)
                || ((safe_body.contains("@J.1") || safe_body.contains("@워니"))
                    && (safe_body.contains("컨펌")
                        || safe_body.contains("전달드립니다")
                        || safe_body.contains("승인")));

            if is_daily_report {
                let (dec_lines, _done_lines, _status_lines) = parse_daily_report_sections(&safe_body);
                for dl in dec_lines {
                    let topic_k = normalize_topic_key(&dl);
                    let key = format!("{}::{}", room.room_id, topic_k);
                    let cits = match_company_citations(&dl, &m.attachments, assets, true, 3);
                    for c in &cits {
                        room_citations_map.insert(c.asset_public_id.clone(), c.clone());
                        all_citations_map.insert(c.asset_public_id.clone(), c.clone());
                    }
                    let mut amounts = extract_krw_amounts(&dl);
                    let mut title_won_sum = 0i64;
                    let mut enriched_from_notion = false;
                    for c in &cits {
                        for a in extract_krw_amounts(&c.title) {
                            if !amounts.contains(&a) {
                                if let Some(w) = parse_krw_to_won(&a) {
                                    title_won_sum += w;
                                }
                                amounts.push(a);
                                enriched_from_notion = true;
                            }
                        }
                    }
                    amounts.truncate(3);
                    let total_label = if title_won_sum > 0 {
                        format!("총 {}", format_won_compact(title_won_sum))
                    } else if let Some(first) = amounts.first().and_then(|a| parse_krw_to_won(a)) {
                        format_won_compact(first)
                    } else {
                        String::new()
                    };

                    let mut missing = Vec::new();
                    if extract_krw_amounts(&dl).is_empty() {
                        if enriched_from_notion {
                            missing.push("카톡 본문 금액 미기재 (노션에서 자동 확인)".to_string());
                        } else {
                            missing.push("금액 미기재".to_string());
                        }
                    }
                    if extract_deadline_line(&dl).is_empty() {
                        missing.push("마감일 미기재".to_string());
                    }

                    let (confirmed_status, confirmed_note) = if let Some(cm) = later_ceo_confirm {
                        (
                            "confirmed".to_string(),
                            format!(
                                "{} · {} '{}'",
                                cm.sender,
                                format_kst_short(cm.msg_ts),
                                cm.body.trim().chars().take(40).collect::<String>()
                            ),
                        )
                    } else {
                        ("pending".to_string(), String::new())
                    };

                    if let Some(existing) = all_decisions_map.get_mut(&key) {
                        existing.repeat_count += 1;
                        if m.msg_ts >= existing.seen_ts {
                            existing.seen_ts = m.msg_ts;
                            existing.source_msg_id = m.id;
                            existing.seen_at_kst = format_kst_short(m.msg_ts);
                        }
                        if existing.total_amount_label.is_empty() && !total_label.is_empty() {
                            existing.total_amount_label = total_label;
                        }
                        for c in cits {
                            if !existing
                                .citations
                                .iter()
                                .any(|ec| ec.asset_public_id == c.asset_public_id)
                            {
                                existing.citations.push(c);
                            }
                        }
                        if existing.status != "confirmed" && confirmed_status == "confirmed" {
                            existing.status = confirmed_status;
                            existing.confirmed_note = confirmed_note;
                        }
                    } else {
                        let summary_txt = if !cits.is_empty() {
                            let titles: Vec<String> =
                                cits.iter().take(2).map(|c| c.title.clone()).collect();
                            format!("{} — {}", dl, titles.join(" / "))
                        } else {
                            dl.clone()
                        };
                        let (ceo_d, staff_d) = build_decision_drafts(
                            &room.room_name,
                            &m.sender,
                            &dl,
                            &[],
                            "",
                            "",
                            "",
                            &total_label,
                            &missing,
                            &cits,
                        );
                        all_decisions_map.insert(
                            key,
                            DecisionItem {
                                id: format!("dec_{}", m.id),
                                room_id: room.room_id.clone(),
                                room_name: room.room_name.clone(),
                                source_msg_id: m.id,
                                seen_ts: m.msg_ts,
                                sender: m.sender.clone(),
                                seen_at_kst: format_kst_short(m.msg_ts),
                                status: confirmed_status,
                                title: dl,
                                summary: summary_txt,
                                sub_items: Vec::new(),
                                recommendation: String::new(),
                                options_brief: String::new(),
                                deadline_text: String::new(),
                                deadline_short: String::new(),
                                total_amount_label: total_label,
                                amounts,
                                repeat_count: 1,
                                missing_info: missing,
                                confirmed_note,
                                citations: cits,
                                ceo_brief_draft: ceo_d,
                                staff_followup_draft: staff_d,
                            },
                        );
                    }
                }
            } else if is_standalone_decision {
                let parsed = parse_structured_decision_card(&safe_body);
                let title = parsed.title;
                let topic_k = normalize_topic_key(&title);
                let key = format!("{}::{}", room.room_id, topic_k);
                let cits = match_company_citations(&safe_body, &m.attachments, assets, true, 4);
                for c in &cits {
                    room_citations_map.insert(c.asset_public_id.clone(), c.clone());
                    all_citations_map.insert(c.asset_public_id.clone(), c.clone());
                }

                let deadline_line = extract_deadline_line(&safe_body);
                let hope_ymd = parse_ymd_from_text(&deadline_line);
                let is_overdue = hope_ymd
                    .as_deref()
                    .map(|d| d < anchor_ymd.as_str())
                    .unwrap_or(false);

                let deadline_short = if is_overdue && !parsed.final_deadline.is_empty() {
                    format!("희망일 경과 (최종 {})", parsed.final_deadline)
                } else if !parsed.hope_deadline.is_empty() {
                    parsed.hope_deadline.clone()
                } else if !deadline_line.is_empty() {
                    short_date_from_line(&deadline_line)
                } else {
                    String::new()
                };

                let mut amounts = parsed.headline_amounts.clone();
                if amounts.is_empty() {
                    for c in &cits {
                        for a in extract_krw_amounts(&c.title) {
                            if !amounts.contains(&a) {
                                amounts.push(a);
                            }
                        }
                    }
                }
                if amounts.is_empty() {
                    amounts = extract_krw_amounts(&safe_body).into_iter().take(2).collect();
                }
                amounts.truncate(3);

                let total_amount_label = if parsed.total_won > 0 {
                    format!("총 {}", format_won_compact(parsed.total_won))
                } else if let Some(first_w) = amounts.first().and_then(|a| parse_krw_to_won(a)) {
                    format_won_compact(first_w)
                } else {
                    String::new()
                };

                let mut missing = Vec::new();
                if amounts.is_empty()
                    && (safe_body.contains("비용") || safe_body.contains("지급") || safe_body.contains("정산"))
                {
                    missing.push("금액 미기재".to_string());
                }
                if deadline_short.is_empty() {
                    missing.push("희망 마감일 미기재".to_string());
                }
                if !safe_body.contains("http") && cits.is_empty() {
                    missing.push("근거 노션 링크 미첨부".to_string());
                }

                // Determine status cleanly (confirmed by CEO reply OR dropped from a newer daily report -> resolved!)
                let dropped_in_newer_report = latest_daily_report_ts > m.msg_ts
                    && !latest_daily_dec_keys.contains(&topic_k)
                    && !latest_daily_dec_keys
                        .iter()
                        .any(|dk| !dk.is_empty() && (topic_k.contains(dk) || dk.contains(&topic_k)));

                let (status, confirmed_note) = if let Some(cm) = later_ceo_confirm {
                    (
                        "confirmed".to_string(),
                        format!(
                            "{} · {} '{}'",
                            cm.sender,
                            format_kst_short(cm.msg_ts),
                            cm.body.trim().chars().take(40).collect::<String>()
                        ),
                    )
                } else if dropped_in_newer_report {
                    (
                        "resolved".to_string(),
                        format!("이후 일일 보고({}) 결정 요청에서 제외됨", format_kst_date_kor(latest_daily_report_ts)),
                    )
                } else if is_overdue {
                    ("overdue".to_string(), String::new())
                } else {
                    ("pending".to_string(), String::new())
                };

                let summary_clean = if !parsed.sub_items.is_empty() && !parsed.recommendation.is_empty() {
                    format!("{} · 권고: {}", parsed.sub_items.join(" / "), parsed.recommendation)
                } else if !parsed.sub_items.is_empty() && !parsed.options_brief.is_empty() {
                    format!("{} · 선택: {}", parsed.sub_items.join(" / "), parsed.options_brief)
                } else if !parsed.recommendation.is_empty() {
                    format!("권고: {}", parsed.recommendation)
                } else if !parsed.options_brief.is_empty() {
                    format!("선택: {}", parsed.options_brief)
                } else {
                    safe_body
                        .lines()
                        .map(str::trim)
                        .filter(|l| !l.is_empty() && !l.starts_with("http") && !l.starts_with('@'))
                        .take(2)
                        .collect::<Vec<_>>()
                        .join(" · ")
                        .chars()
                        .take(160)
                        .collect()
                };

                let (ceo_d, staff_d) = build_decision_drafts(
                    &room.room_name,
                    &m.sender,
                    &title,
                    &parsed.sub_items,
                    &parsed.recommendation,
                    &parsed.options_brief,
                    &deadline_short,
                    &total_amount_label,
                    &missing,
                    &cits,
                );

                if let Some(existing) = all_decisions_map.get_mut(&key) {
                    existing.repeat_count += 1;
                    if m.msg_ts >= existing.seen_ts {
                        existing.seen_ts = m.msg_ts;
                        existing.source_msg_id = m.id;
                        existing.seen_at_kst = format_kst_short(m.msg_ts);
                    }
                    if existing.sub_items.is_empty() && !parsed.sub_items.is_empty() {
                        existing.sub_items = parsed.sub_items;
                    }
                    if existing.recommendation.is_empty() && !parsed.recommendation.is_empty() {
                        existing.recommendation = parsed.recommendation;
                    }
                    if existing.options_brief.is_empty() && !parsed.options_brief.is_empty() {
                        existing.options_brief = parsed.options_brief;
                    }
                    if existing.deadline_text.is_empty() && !deadline_line.is_empty() {
                        existing.deadline_text = deadline_line;
                    }
                    if existing.deadline_short.is_empty() && !deadline_short.is_empty() {
                        existing.deadline_short = deadline_short;
                    }
                    if existing.total_amount_label.is_empty() && !total_amount_label.is_empty() {
                        existing.total_amount_label = total_amount_label;
                    }
                    if !summary_clean.is_empty() {
                        existing.summary = summary_clean;
                    }
                    existing.ceo_brief_draft = ceo_d;
                    existing.staff_followup_draft = staff_d;
                    for c in cits {
                        if !existing
                            .citations
                            .iter()
                            .any(|ec| ec.asset_public_id == c.asset_public_id)
                        {
                            existing.citations.push(c);
                        }
                    }
                    if status == "overdue" && existing.status == "pending" {
                        existing.status = "overdue".to_string();
                    }
                } else {
                    all_decisions_map.insert(
                        key,
                        DecisionItem {
                            id: format!("dec_{}", m.id),
                            room_id: room.room_id.clone(),
                            room_name: room.room_name.clone(),
                            source_msg_id: m.id,
                            seen_ts: m.msg_ts,
                            sender: m.sender.clone(),
                            seen_at_kst: format_kst_short(m.msg_ts),
                            status,
                            title,
                            summary: summary_clean,
                            sub_items: parsed.sub_items,
                            recommendation: parsed.recommendation,
                            options_brief: parsed.options_brief,
                            deadline_text: deadline_line,
                            deadline_short,
                            total_amount_label,
                            amounts,
                            repeat_count: 1,
                            missing_info: missing,
                            confirmed_note,
                            citations: cits,
                            ceo_brief_draft: ceo_d,
                            staff_followup_draft: staff_d,
                        },
                    );
                }
            }

            // 3. Extract ONLY Upcoming Schedules & Meetings (filter out past dates & pure reminder chatter)
            let is_meeting_notice = (safe_body.contains("■ 미팅명")
                || safe_body.contains("■ 일시")
                || safe_body.contains("데이터회의 일정")
                || safe_body.contains("대면 보고 일정")
                || (safe_body.contains("2027년 1월") && safe_body.contains("일정")))
                && !safe_body.contains("리마인드드립니다");

            if is_meeting_notice {
                let mut m_title = String::new();
                let mut m_when = String::new();
                let mut m_place = String::new();
                let mut m_att = Vec::new();
                let mut in_att = false;
                for raw in safe_body.lines() {
                    let l = raw.trim();
                    if l.contains("미팅명") {
                        in_att = false;
                        if let Some((_, v)) = l.split_once(':') {
                            m_title = v.trim().to_string();
                        }
                    } else if l.contains("■ 일시") || l.starts_with("- 일정") {
                        in_att = false;
                        if let Some((_, v)) = l.split_once(':') {
                            m_when = v.trim().to_string();
                        }
                    } else if l.contains("■ 장소") {
                        in_att = false;
                        if let Some((_, v)) = l.split_once(':') {
                            m_place = v.trim().to_string();
                        }
                    } else if l.contains("■ 참석자") || l.starts_with("- 참석자") {
                        in_att = true;
                        if let Some((_, v)) = l.split_once(':') {
                            let vt = v.trim();
                            if !vt.is_empty() {
                                m_att.push(vt.to_string());
                            }
                        }
                    } else if in_att && (l.starts_with('-') || l.starts_with('·')) {
                        m_att.push(l.trim_start_matches(&['-', '·', ' '][..]).to_string());
                    } else if l.is_empty() {
                        in_att = false;
                    }
                }
                if m_title.is_empty() {
                    m_title = safe_body
                        .lines()
                        .map(str::trim)
                        .find(|l| !l.is_empty() && (l.starts_with('[') || l.contains("일정") || l.contains("미팅")))
                        .unwrap_or("예정 미팅 · 일정")
                        .trim_matches(&['[', ']'][..])
                        .chars()
                        .take(50)
                        .collect();
                }
                if m_when.is_empty() {
                    m_when = extract_deadline_line(&safe_body);
                }
                let event_ymd = parse_ymd_from_text(&m_when)
                    .or_else(|| parse_ymd_from_text(&safe_body))
                    .unwrap_or_default();
                // Skip schedules already in the past relative to anchor_ymd!
                if !event_ymd.is_empty() && event_ymd < anchor_ymd {
                    continue;
                }
                let when_short = m_when
                    .replace("2027년 ", "")
                    .replace("2026년 ", "")
                    .replace("월 ", "/")
                    .replace("일", "")
                    .chars()
                    .take(26)
                    .collect::<String>();
                let s_key = format!("{}::{}", normalize_topic_key(&m_title), event_ymd);
                if seen_schedule_keys.insert(s_key) {
                    let cits = match_company_citations(&safe_body, &m.attachments, assets, false, 3);
                    for c in &cits {
                        room_citations_map.insert(c.asset_public_id.clone(), c.clone());
                        all_citations_map.insert(c.asset_public_id.clone(), c.clone());
                    }
                    room_has_schedule = true;
                    room_highlights.push(RoomHighlight {
                        kind: "일정".to_string(),
                        text: format!(
                            "{} ({})",
                            m_title,
                            if when_short.is_empty() {
                                format_kst_short(m.msg_ts)
                            } else {
                                when_short.clone()
                            }
                        ),
                        time_kst: format_kst_short(m.msg_ts),
                        source_msg_id: m.id,
                    });
                    schedules.push(ScheduleItem {
                        id: format!("sch_{}", m.id),
                        room_id: room.room_id.clone(),
                        room_name: room.room_name.clone(),
                        source_msg_id: m.id,
                        sender: m.sender.clone(),
                        title: m_title,
                        when_text: m_when,
                        when_short,
                        event_ymd,
                        location: m_place,
                        attendees: m_att.join(" / "),
                        summary: safe_body
                            .lines()
                            .map(str::trim)
                            .filter(|l| !l.is_empty())
                            .take(3)
                            .collect::<Vec<_>>()
                            .join(" · ")
                            .chars()
                            .take(180)
                            .collect(),
                        citations: cits,
                    });
                }
            }

            // 4. DB / Ad Spend & CEO Directives
            if safe_body.contains("DB 유입 보고") || (safe_body.contains("광고비") && safe_body.contains("DB")) {
                let headline_line = safe_body
                    .lines()
                    .map(str::trim)
                    .find(|l| l.contains("DB") && l.contains("광고비"))
                    .unwrap_or("일일 DB 유입 · 광고비 보고");
                let short_db = headline_line
                    .split_once('|')
                    .map(|(_, rhs)| rhs.trim().to_string())
                    .unwrap_or_else(|| headline_line.trim_start_matches("1)").trim().to_string());
                let summary_line = safe_body
                    .lines()
                    .map(str::trim)
                    .filter(|l| l.contains("DB") || l.contains("광고비") || l.contains("바비톡") || l.contains("강남언니"))
                    .take(4)
                    .collect::<Vec<_>>()
                    .join(" · ");
                marketing_signals.push(MarketingSignal {
                    kind: "ad_spend".to_string(),
                    room_id: room.room_id.clone(),
                    room_name: room.room_name.clone(),
                    source_msg_id: m.id,
                    time_kst: format_kst_short(m.msg_ts),
                    title: "일일 DB 유입 · 광고비".to_string(),
                    detail: summary_line.chars().take(180).collect(),
                    short_line: short_db.chars().take(65).collect(),
                    status_tone: "info".to_string(),
                });
                room_highlights.push(RoomHighlight {
                    kind: "지표".to_string(),
                    text: short_db.chars().take(90).collect(),
                    time_kst: format_kst_short(m.msg_ts),
                    source_msg_id: m.id,
                });
            }

            if is_ceo_sender(&m.sender)
                && (safe_body.contains("이중정산")
                    || safe_body.contains("진행상황 공유 부탁")
                    || safe_body.contains("무조건"))
            {
                let snippet: String = safe_body.replace('\n', " ").chars().take(120).collect();
                let short_dir = if safe_body.contains("커넥트") && safe_body.contains("이중정산") {
                    "커넥트웰 외 유입 이중정산 방지 별도 정리".to_string()
                } else {
                    snippet.chars().take(55).collect()
                };
                marketing_signals.push(MarketingSignal {
                    kind: "directive".to_string(),
                    room_id: room.room_id.clone(),
                    room_name: room.room_name.clone(),
                    source_msg_id: m.id,
                    time_kst: format_kst_short(m.msg_ts),
                    title: format!("대표 지시 ({})", m.sender),
                    detail: snippet.clone(),
                    short_line: short_dir,
                    status_tone: "warn".to_string(),
                });
                room_highlights.push(RoomHighlight {
                    kind: "지시".to_string(),
                    text: snippet,
                    time_kst: format_kst_short(m.msg_ts),
                    source_msg_id: m.id,
                });
            }

            if safe_body.contains("dev.tudentalclinic.com") || safe_body.contains("QA 작성") {
                let wkey = format!("qa::{}", room.room_id);
                if seen_watch_keys.insert(wkey) {
                    let cits = match_company_citations(&safe_body, &m.attachments, assets, false, 2);
                    for c in &cits {
                        room_citations_map.insert(c.asset_public_id.clone(), c.clone());
                        all_citations_map.insert(c.asset_public_id.clone(), c.clone());
                    }
                    let txt: String = safe_body.replace('\n', " ").chars().take(140).collect();
                    watch_items.push(WatchItem {
                        room_id: room.room_id.clone(),
                        room_name: room.room_name.clone(),
                        source_msg_id: m.id,
                        sender: m.sender.clone(),
                        time_kst: format_kst_short(m.msg_ts),
                        title: "홈페이지 1월 진료일정 QA · dev 반영 확인".to_string(),
                        detail: txt.clone(),
                        citations: cits,
                    });
                    room_highlights.push(RoomHighlight {
                        kind: "현황".to_string(),
                        text: "홈페이지 1월 진료일정 QA · dev 선반영 확인".to_string(),
                        time_kst: format_kst_short(m.msg_ts),
                        source_msg_id: m.id,
                    });
                }
            }
        }

        // Latest rank snapshot compressed cleanly
        if let Some((_day, latest_rank_msg)) = latest_rank_by_day.iter().next_back() {
            let (full_rank, short_rank) = compress_rank_report(&scrub_inline_phi(&latest_rank_msg.body));
            marketing_signals.push(MarketingSignal {
                kind: "ranking".to_string(),
                room_id: room.room_id.clone(),
                room_name: room.room_name.clone(),
                source_msg_id: latest_rank_msg.id,
                time_kst: format_kst_short(latest_rank_msg.msg_ts),
                title: "바비톡 · 강남언니 최신 노출 순위 (압축)".to_string(),
                detail: full_rank,
                short_line: short_rank.clone(),
                status_tone: "good".to_string(),
            });
            room_highlights.push(RoomHighlight {
                kind: "지표".to_string(),
                text: short_rank,
                time_kst: format_kst_short(latest_rank_msg.msg_ts),
                source_msg_id: latest_rank_msg.id,
            });
        }

        // Extract latest daily report status bullets -> watch_items
        if let Some(rep_idx) = latest_daily_report_idx {
            let m = &msgs[rep_idx];
            let safe_body = scrub_inline_phi(&m.body);
            let (_decs, _dones, status_lines) = parse_daily_report_sections(&safe_body);
            for sl in status_lines.into_iter().take(6) {
                let wkey = format!("{}::{}", room.room_id, normalize_topic_key(&sl));
                if !seen_watch_keys.insert(wkey) {
                    continue;
                }
                let cits = match_company_citations(&sl, &m.attachments, assets, false, 2);
                for c in &cits {
                    room_citations_map.insert(c.asset_public_id.clone(), c.clone());
                    all_citations_map.insert(c.asset_public_id.clone(), c.clone());
                }
                let detail = if let Some(first) = cits.first() {
                    format!("근거 연결: [{}] {}", first.source_label, first.title)
                } else {
                    "진행 현황 보고 항목".to_string()
                };
                watch_items.push(WatchItem {
                    room_id: room.room_id.clone(),
                    room_name: room.room_name.clone(),
                    source_msg_id: m.id,
                    sender: m.sender.clone(),
                    time_kst: format_kst_short(m.msg_ts),
                    title: sl.clone(),
                    detail,
                    citations: cits,
                });
                room_highlights.push(RoomHighlight {
                    kind: "현황".to_string(),
                    text: sl,
                    time_kst: format_kst_short(m.msg_ts),
                    source_msg_id: m.id,
                });
            }
        }

        // Collect room-level decisions into highlights
        for d in all_decisions_map.values() {
            if d.room_id == room.room_id {
                let is_open = d.status == "overdue" || d.status == "pending";
                if is_open {
                    room_pending_decisions += 1;
                }
                let tag = match d.status.as_str() {
                    "overdue" | "pending" => "결정",
                    "confirmed" => "컨펌됨",
                    _ => "정리됨",
                };
                let amt_suffix = if !d.total_amount_label.is_empty() {
                    format!(" ({})", d.total_amount_label)
                } else {
                    String::new()
                };
                room_highlights.push(RoomHighlight {
                    kind: tag.to_string(),
                    text: format!("{}{}", d.title, amt_suffix),
                    time_kst: d.seen_at_kst.clone(),
                    source_msg_id: d.source_msg_id,
                });
            }
        }

        if room_citations_map.is_empty() {
            let room_blob: String = msgs
                .iter()
                .rev()
                .take(15)
                .map(|m| scrub_inline_phi(&m.body))
                .collect::<Vec<_>>()
                .join("\n");
            let fallback_query = format!("{} {}", room.room_name, room_blob);
            for c in match_company_citations(&fallback_query, &[], assets, false, 3) {
                room_citations_map.insert(c.asset_public_id.clone(), c.clone());
                all_citations_map.insert(c.asset_public_id.clone(), c);
            }
        }

        if room_highlights.is_empty() {
            for m in msgs.iter().rev().filter(|m| !is_system_noise(&m.body)).take(3) {
                room_highlights.push(RoomHighlight {
                    kind: "현황".to_string(),
                    text: scrub_inline_phi(&m.body)
                        .replace('\n', " ")
                        .chars()
                        .take(100)
                        .collect(),
                    time_kst: format_kst_short(m.msg_ts),
                    source_msg_id: m.id,
                });
            }
        }

        room_highlights.sort_by_key(|h| match h.kind.as_str() {
            "결정" => 0,
            "일정" => 1,
            "지시" => 2,
            "지표" => 3,
            "현황" => 4,
            "컨펌됨" => 5,
            _ => 6,
        });
        room_highlights.truncate(6);

        let (status_level, status_label) = if room_pending_decisions > 0 {
            (
                "action".to_string(),
                format!("결정 필요 {room_pending_decisions}건"),
            )
        } else if room_has_schedule {
            ("watch".to_string(), "일정 · 준비 확인".to_string())
        } else {
            ("calm".to_string(), "정상 공유 중".to_string())
        };

        let one_liner = if let Some(first_h) = room_highlights.first() {
            format!("[{}] {}", first_h.kind, first_h.text)
        } else {
            "최근 공유된 주요 메시지 요약".to_string()
        };

        let room_cits: Vec<EvidenceCitation> =
            room_citations_map.into_values().take(5).collect();
        let hl_bullets: String = room_highlights
            .iter()
            .take(3)
            .map(|h| format!("· [{}] {}", h.kind, h.text))
            .collect::<Vec<_>>()
            .join("\n");
        let top_src_hint = room_cits
            .first()
            .map(|c| {
                if !c.external_url.is_empty() {
                    format!("\n· 근거: {}", c.external_url)
                } else {
                    format!("\n· 근거: {}", c.title)
                }
            })
            .unwrap_or_default();

        let report_supplement_draft = format!(
            "{} 요약 ({})\n{}{}",
            room.room_name, anchor_date_kor, hl_bullets, top_src_hint
        );
        let staff_followup_draft = format!(
            "{} 확인 요청드립니다.\n대표님 보고 전 아래 2가지만 한 줄로 보강 부탁드립니다.\n1) 핵심 선택지(A/B안) 및 확정 금액\n2) 희망 마감일 및 노션 링크",
            room.room_name
        );

        room_summaries.push(RoomBriefingCard {
            room_id: room.room_id.clone(),
            room_name: room.room_name.clone(),
            platform: room.platform.clone(),
            member_count: room.member_count,
            unread_count: room.unread_count,
            message_count: msgs.len(),
            last_activity_kst,
            status_level,
            status_label,
            one_liner,
            highlights: room_highlights,
            citations: room_cits,
            report_supplement_draft,
            staff_followup_draft,
        });
    }

    // Sort decisions: overdue -> pending -> confirmed -> resolved, newest first
    let mut decisions: Vec<DecisionItem> = all_decisions_map.into_values().collect();
    decisions.sort_by(|a, b| {
        let rank = |s: &str| match s {
            "overdue" => 0,
            "pending" => 1,
            "confirmed" => 2,
            _ => 3,
        };
        rank(&a.status)
            .cmp(&rank(&b.status))
            .then_with(|| b.seen_ts.cmp(&a.seen_ts))
            .then_with(|| b.source_msg_id.cmp(&a.source_msg_id))
    });

    schedules.sort_by(|a, b| a.event_ymd.cmp(&b.event_ymd).then_with(|| a.title.cmp(&b.title)));

    room_summaries.sort_by(|a, b| {
        let rank = |s: &str| match s {
            "action" => 0,
            "watch" => 1,
            _ => 2,
        };
        rank(&a.status_level)
            .cmp(&rank(&b.status_level))
            .then_with(|| a.room_name.cmp(&b.room_name))
    });

    let pending_decisions = decisions
        .iter()
        .filter(|d| d.status == "overdue" || d.status == "pending")
        .count();
    let overdue_decisions = decisions.iter().filter(|d| d.status == "overdue").count();
    let all_citations: Vec<EvidenceCitation> = all_citations_map.into_values().collect();

    let headline = format!(
        "즐겨찾기 {}개 방 실시간 요약 · 지금 결정 필요 {}건{} · 예정 일정 {}건 · 노션/시트 근거 {}건 연결",
        rooms.len(),
        pending_decisions,
        if overdue_decisions > 0 {
            format!(" (마감 경과 {overdue_decisions}건)")
        } else {
            String::new()
        },
        schedules.len(),
        all_citations.len()
    );

    let ceo_digest_text = build_ceo_digest_text(
        &anchor_date_kor,
        rooms.len(),
        &decisions,
        &schedules,
        &marketing_signals,
    );

    ExecutiveBriefingPayload {
        generated_at_kst: format_kst_full_now(),
        favorite_room_count: rooms.len(),
        total_messages_analyzed: total_messages,
        ai_mode: "deterministic".to_string(),
        ai_model: "deterministic-rust".to_string(),
        headline,
        kpi: BriefingKpi {
            pending_decisions,
            overdue_decisions,
            upcoming_schedules: schedules.len(),
            active_rooms: rooms.len(),
            linked_sources: all_citations.len(),
        },
        decisions,
        schedules,
        marketing_signals,
        watch_items,
        room_summaries,
        all_citations,
        ceo_digest_text,
    }
}

/// Builds a crisp, Chief-of-Staff grade KakaoTalk briefing designed to fit in ONE bubble
/// without KakaoTalk's `전체보기 >` truncation (~450 chars max, clean Korean prose, zero raw dumps).
fn build_ceo_digest_text(
    date_kor: &str,
    room_count: usize,
    decisions: &[DecisionItem],
    schedules: &[ScheduleItem],
    signals: &[MarketingSignal],
) -> String {
    let mut lines = vec![
        format!("{date_kor} 핵심 브리핑 (즐겨찾기 {room_count}방)"),
        String::new(),
    ];

    let open_decs: Vec<&DecisionItem> = decisions
        .iter()
        .filter(|d| d.status == "overdue" || d.status == "pending")
        .collect();

    lines.push(format!("■ 지금 결정 필요 ({}건)", open_decs.len()));
    if open_decs.is_empty() {
        lines.push("· 미결정 안건 없음".to_string());
    } else {
        for (i, d) in open_decs.iter().take(3).enumerate() {
            let meta = if !d.total_amount_label.is_empty() {
                format!(" ({} · {})", d.total_amount_label, short_room_tag(&d.room_name))
            } else {
                format!(" ({})", short_room_tag(&d.room_name))
            };
            lines.push(format!("{}. {}{}", i + 1, d.title, meta));
            if !d.sub_items.is_empty() {
                let compact_subs: Vec<String> = d
                    .sub_items
                    .iter()
                    .take(2)
                    .map(|s| s.replace(" 상표", "").replace(" 영상 2건", ""))
                    .collect();
                lines.push(format!(" · {}", compact_subs.join(" / ")));
            }
            let tail_part = if !d.recommendation.is_empty() {
                format!("권고: {}", d.recommendation)
            } else if !d.options_brief.is_empty() {
                format!("선택: {}", d.options_brief.replace("A안. ", "A ").replace("B안. ", "B "))
            } else {
                String::new()
            };
            let dl_part = if !d.deadline_short.is_empty() {
                let short_dl = d
                    .deadline_short
                    .replace("(금) 18:00", "")
                    .replace("(수) 18:00", " 18시")
                    .replace(" 18:00", " 18시");
                format!("마감 {short_dl}")
            } else {
                String::new()
            };
            match (tail_part.is_empty(), dl_part.is_empty()) {
                (false, false) => lines.push(format!(" · {tail_part} | {dl_part}")),
                (false, true) => lines.push(format!(" · {tail_part}")),
                (true, false) => lines.push(format!(" · {dl_part}")),
                (true, true) => {}
            }
        }
    }

    if !schedules.is_empty() {
        lines.push(String::new());
        lines.push("■ 다가오는 일정".to_string());
        for s in schedules.iter().take(3) {
            let clean_title = s
                .title
                .trim_end_matches(" 일정")
                .replace("진행 현황 대면 보고", "대면 보고")
                .trim()
                .to_string();
            let clean_when = s
                .when_short
                .replace("~17:00", "")
                .replace("~21시", "");
            let short_loc = if s.location.contains("서초W타워") {
                " (서초W타워 13층)".to_string()
            } else if !s.location.is_empty() {
                format!(" ({})", s.location.chars().take(14).collect::<String>())
            } else {
                String::new()
            };
            lines.push(format!("· {} {}{}", clean_when, clean_title, short_loc));
        }
    }

    let mut sig_lines: Vec<String> = Vec::new();
    if let Some(rk) = signals.iter().rev().find(|s| s.kind == "ranking") {
        sig_lines.push(format!("· 순위: {}", rk.short_line.replace(" (오가닉)", "(오가닉)")));
    }
    if let Some(ad) = signals.iter().rev().find(|s| s.kind == "ad_spend") {
        sig_lines.push(format!("· 유입: {}", ad.short_line));
    }
    if let Some(dir) = signals.iter().rev().find(|s| s.kind == "directive") {
        sig_lines.push(format!("· 지시: {}", dir.short_line));
    }
    if !sig_lines.is_empty() {
        lines.push(String::new());
        lines.push("■ 핵심 변동".to_string());
        lines.extend(sig_lines);
    }

    lines.push(String::new());
    lines.push("노션 출처·상세: https://moa.qaredi.com/hub/".to_string());
    lines.join("\n")
}

/// Applies optional Gemini Flash editorial overlay while strictly preserving verified citations,
/// room IDs, counts, and server-extracted financial facts.
pub fn apply_briefing_gemini_overlay(payload: &mut ExecutiveBriefingPayload, llm_json: &Value) {
    if let Some(hl) = llm_json
        .get("headline")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| s.chars().count() >= 8 && s.chars().count() <= 140)
    {
        payload.headline = scrub_inline_phi(hl);
    }

    if let Some(arr) = llm_json.get("decision_summaries").and_then(|v| v.as_array()) {
        for item in arr {
            let id = item.get("id").and_then(|v| v.as_str()).unwrap_or("");
            let summary = item
                .get("summary")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .unwrap_or("");
            if id.is_empty() || summary.is_empty() {
                continue;
            }
            if let Some(d) = payload.decisions.iter_mut().find(|d| d.id == id) {
                d.summary = scrub_inline_phi(summary);
            }
        }
    }

    if let Some(arr) = llm_json.get("room_one_liners").and_then(|v| v.as_array()) {
        for item in arr {
            let rid = item.get("room_id").and_then(|v| v.as_str()).unwrap_or("");
            let line = item
                .get("one_liner")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .unwrap_or("");
            if rid.is_empty() || line.is_empty() {
                continue;
            }
            if let Some(rc) = payload.room_summaries.iter_mut().find(|r| r.room_id == rid) {
                rc.one_liner = scrub_inline_phi(line);
            }
        }
    }

    if let Some(digest) = llm_json
        .get("ceo_digest_text")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| s.chars().count() >= 60 && s.chars().count() <= 550)
    {
        payload.ceo_digest_text = scrub_inline_phi(digest);
    }
}

/// Builds a compact, PHI-scrubbed prompt context for Gemini Flash editorial polish.
pub fn build_gemini_briefing_prompt_context(payload: &ExecutiveBriefingPayload) -> String {
    let mut ctx = format!(
        "기준 시각: {} | 즐겨찾기 방 {}개 | 결정 필요 {}건 | 예정 일정 {}건\n\n[현재 미결정 안건]\n",
        payload.generated_at_kst,
        payload.favorite_room_count,
        payload.kpi.pending_decisions,
        payload.kpi.upcoming_schedules
    );
    for d in payload
        .decisions
        .iter()
        .filter(|d| d.status == "overdue" || d.status == "pending")
        .take(5)
    {
        ctx.push_str(&format!(
            "- id={} | 방={} | 제목={} | 금액={} | 구성={:?} | 권고={} | 선택={} | 마감={}\n",
            d.id,
            short_room_tag(&d.room_name),
            d.title,
            d.total_amount_label,
            d.sub_items,
            d.recommendation,
            d.options_brief,
            d.deadline_short
        ));
    }
    ctx.push_str("\n[예정 일정]\n");
    for s in payload.schedules.iter().take(4) {
        ctx.push_str(&format!("- {} {} ({})\n", s.when_short, s.title, s.location));
    }
    ctx.push_str("\n[핵심 변동]\n");
    for sig in payload.marketing_signals.iter().take(4) {
        ctx.push_str(&format!("- {}: {}\n", sig.title, sig.short_line));
    }
    ctx.push_str("\n[방별 하이라이트]\n");
    for r in &payload.room_summaries {
        let hl: Vec<String> = r
            .highlights
            .iter()
            .take(3)
            .map(|h| format!("[{}] {}", h.kind, h.text))
            .collect();
        ctx.push_str(&format!(
            "- room_id={} | 방={} | 상태={} | 요약={}\n",
            r.room_id,
            r.room_name,
            r.status_label,
            hl.join(" / ")
        ));
    }
    scrub_inline_phi(&ctx)
}

/// Analyzes a single KakaoTalk/Telegram message bubble for the in-chat `✦ 해독 · 초안` copilot.
pub fn analyze_message_for_copilot(
    target: &BriefingMessageInput,
    room_context: &[BriefingMessageInput],
    assets: &[GroundableAsset],
) -> MessageCopilotResult {
    let safe_body = scrub_inline_phi(&target.body);
    let is_decision = safe_body.contains("결정 요청")
        || safe_body.contains("컨펌")
        || safe_body.contains("승인")
        || safe_body.contains("의결");

    let mut citations = match_company_citations(&safe_body, &target.attachments, assets, is_decision, 6);

    let (dec_lines, _done, status_lines) = parse_daily_report_sections(&safe_body);
    let mut bullet_matches: Vec<(String, Vec<EvidenceCitation>)> = Vec::new();
    let mut seen_ids: HashSet<String> = citations
        .iter()
        .map(|c| c.asset_public_id.clone())
        .collect();

    for line in dec_lines.iter().chain(status_lines.iter()) {
        let line_is_dec = dec_lines.contains(line);
        let cits = match_company_citations(line, &[], assets, line_is_dec, 2);
        for c in &cits {
            if seen_ids.insert(c.asset_public_id.clone()) {
                citations.push(c.clone());
            }
        }
        bullet_matches.push((line.clone(), cits));
    }
    citations.truncate(6);

    let mut detected_facts = Vec::new();
    let msg_amounts = extract_krw_amounts(&safe_body);
    let mut decision_amounts = msg_amounts.clone();
    for (line, cits) in &bullet_matches {
        if dec_lines.contains(line) {
            for c in cits {
                for a in extract_krw_amounts(&c.title) {
                    if !decision_amounts.contains(&a) {
                        decision_amounts.push(a);
                    }
                }
            }
        }
    }
    if decision_amounts.is_empty() && dec_lines.is_empty() {
        for c in &citations {
            for a in extract_krw_amounts(&c.title) {
                if !decision_amounts.contains(&a) {
                    decision_amounts.push(a);
                }
            }
        }
    }
    decision_amounts.truncate(4);
    let all_amounts = decision_amounts;

    for (line, cits) in &bullet_matches {
        if let Some(first) = cits.first() {
            detected_facts.push(format!(
                "'{}' → [{}] {}",
                line, first.source_label, first.title
            ));
        }
    }
    if !all_amounts.is_empty() {
        detected_facts.push(format!("확인된 금액: {}", all_amounts.join(" / ")));
    }
    if let Some(earlier) = room_context.iter().rev().find(|m| {
        m.id != target.id
            && m.msg_ts < target.msg_ts
            && dec_lines
                .iter()
                .any(|d| m.body.contains(d.trim()) && m.body.len() > safe_body.len())
    }) {
        let parsed_prev = parse_structured_decision_card(&scrub_inline_phi(&earlier.body));
        if !parsed_prev.recommendation.is_empty() {
            detected_facts.push(format!(
                "이전 상세 보고({}) 권고안: {}",
                format_kst_short(earlier.msg_ts),
                parsed_prev.recommendation
            ));
        }
    }

    let mut missing_info = Vec::new();
    if is_decision && msg_amounts.is_empty() {
        if !all_amounts.is_empty() {
            missing_info.push("카톡 본문에 금액 미기재 (노션에서 자동 확인)".to_string());
        } else {
            missing_info.push("금액 미기재".to_string());
        }
    }
    if is_decision && extract_deadline_line(&safe_body).is_empty() {
        missing_info.push("희망 마감일 미기재".to_string());
    }
    if is_decision && !safe_body.contains("A안") && !safe_body.contains("권고:") {
        missing_info.push("실무 권고안(A/B안) 미기재".to_string());
    }
    if safe_body.contains("검토") && !safe_body.contains("까지") {
        missing_info.push("'검토 중' 항목 완료 목표일 미기재".to_string());
    }

    let plain_translation = if !bullet_matches.is_empty() {
        let mut parts = Vec::new();
        if !dec_lines.is_empty() {
            let dec_titles = dec_lines.join(", ");
            let amt_hint = if !all_amounts.is_empty() {
                format!(" (노션 근거 금액: {})", all_amounts.join(" · "))
            } else {
                String::new()
            };
            parts.push(format!("대표님 결정이 필요한 안건은 '{}'입니다{}.", dec_titles, amt_hint));
        }
        if !status_lines.is_empty() {
            parts.push(format!(
                "진행 현황 {}건과 사내 노션/시트 근거 {}건이 연결되었습니다.",
                status_lines.len(),
                citations.len()
            ));
        }
        parts.join(" ")
    } else if is_rank_report(&safe_body) {
        let (_full, short) = compress_rank_report(&safe_body);
        format!("순위 보고 압축: {short}")
    } else if !citations.is_empty() {
        format!(
            "{}님이 공유한 내용이며, 사내 근거 '{}'(외 {}건)와 연결됩니다.",
            target.sender,
            citations[0].title,
            citations.len().saturating_sub(1)
        )
    } else {
        format!(
            "{}님의 메시지입니다. 결론·금액·마감일을 보강해 올리면 의사결정 속도가 빨라집니다.",
            target.sender
        )
    };

    let mut expected_ceo_questions = Vec::new();
    if is_decision {
        expected_ceo_questions.push("총 집행 금액과 최종 마감일이 언제인가요?".to_string());
        expected_ceo_questions.push("실무에서 추천하는 안(A/B안)과 이유는 무엇인가요?".to_string());
    }
    if safe_body.contains("검토") {
        expected_ceo_questions.push("언제까지 어떤 기준으로 결론을 낼 예정인가요?".to_string());
    }
    if safe_body.contains("기공료") || safe_body.contains("2611") {
        expected_ceo_questions.push("전월 대비 증감 사유와 제로랩 상계 항목이 확정되었나요?".to_string());
    }
    if expected_ceo_questions.is_empty() {
        expected_ceo_questions.push("지금 대표님이 바로 결정해야 할 항목이 있나요?".to_string());
    }

    let mut supp_lines = vec![format!(
        "{} 보강 요약 ({})",
        short_room_tag(&target.room_name),
        format_kst_date_kor(target.msg_ts)
    )];
    supp_lines.push(format!("· 핵심: {plain_translation}"));
    if !all_amounts.is_empty() {
        supp_lines.push(format!("· 금액: {}", all_amounts.join(" + ")));
    }
    for c in citations.iter().take(2) {
        if !c.external_url.is_empty() {
            supp_lines.push(format!("· 근거: {} ({})", c.title, c.external_url));
        } else {
            supp_lines.push(format!("· 근거: {}", c.title));
        }
    }

    let missing_bullet = if missing_info.is_empty() {
        "관련 노션 링크 및 추천안".to_string()
    } else {
        missing_info.join(" / ")
    };
    let staff_followup_draft = format!(
        "{}님, 방금 올려주신 보고 건 대표님 공유 전 확인 부탁드립니다.\n· 보강 요청: {}\n확인해 주시면 정리해서 대표님께 바로 전달드리겠습니다.",
        target.sender, missing_bullet
    );

    MessageCopilotResult {
        msg_id: target.id,
        room_id: target.room_id.clone(),
        room_name: target.room_name.clone(),
        sender: target.sender.clone(),
        time_kst: format_kst_short(target.msg_ts),
        ai_mode: "deterministic".to_string(),
        plain_translation,
        detected_facts,
        missing_info,
        expected_ceo_questions,
        citations,
        report_supplement_draft: supp_lines.join("\n"),
        staff_followup_draft,
    }
}

/// Detects the user's self-chat room ID (strictly `member_count == 1` or room name containing `나와의`).
pub fn is_self_chat_room(room_name: &str, member_count: i32, platform: &str) -> bool {
    if platform != "kakao" {
        return false;
    }
    member_count == 1 || room_name.contains("나와의 채팅") || room_name.contains("나와의 대화")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample_assets() -> Vec<GroundableAsset> {
        vec![
            GroundableAsset {
                public_id: "2a2aaad8-dfa7-4244-b412-bc0879a3aa22".to_string(),
                source_system: "notion_page".to_string(),
                external_id: "43f7d303520581ec87f4de4a6abda328".to_string(),
                external_url: String::new(),
                folder_trail: "TU / 전략기획실".to_string(),
                title: "[결정 요청] 필리핀 MARTH 상표 출원·등록비용 지급일 (3,375,966원)".to_string(),
                summary: "필리핀 MARTH 상표 출원 등록비용 3,375,966원 지급일 결정 요청".to_string(),
                dept_code: "strategy".to_string(),
                plain_excerpt: "희망 마감 2026-12-27".to_string(),
            },
            GroundableAsset {
                public_id: "9e023e8d-f180-4183-bfde-266e403e8ba5".to_string(),
                source_system: "notion_page".to_string(),
                external_id: "4407d30352058123aea6ff1d1fff8e8d".to_string(),
                external_url: String::new(),
                folder_trail: "TU / 전략기획실".to_string(),
                title: "[결정 요청] 인도·태국·영국 상표 등록비용 지급일 (1,760,000원)".to_string(),
                summary: "인도 태국 영국 상표 등록비용 1,760,000원 지급일".to_string(),
                dept_code: "strategy".to_string(),
                plain_excerpt: String::new(),
            },
            GroundableAsset {
                public_id: "4fce5437-e2bb-4101-8af6-47a5b66b8dc1".to_string(),
                source_system: "notion_page".to_string(),
                external_id: "43a7d30352058081bedff9593a193791".to_string(),
                external_url: String::new(),
                folder_trail: "TU / 전략기획실".to_string(),
                title: "GRP-SEO | 의료기기 제조업 1등급 허가".to_string(),
                summary: "제로네이트 의료기기 1등급 제조업 허가 및 인원 세팅".to_string(),
                dept_code: "strategy".to_string(),
                plain_excerpt: String::new(),
            },
            GroundableAsset {
                public_id: "11111111-2222-3333-4444-555555555555".to_string(),
                source_system: "google_sheets".to_string(),
                external_id: "sheet_lab_fee".to_string(),
                external_url: "https://docs.google.com/spreadsheets/d/demo".to_string(),
                folder_trail: "기공료 통합 시트".to_string(),
                title: "기공료 통합 관리 시트 (2025~2026 월별 확정·상계)".to_string(),
                summary: "2611 기공료 및 제로랩 상계 집계표".to_string(),
                dept_code: "ops_support".to_string(),
                plain_excerpt: "2611 본기공소 지급액 111,141,433원".to_string(),
            },
        ]
    }

    #[test]
    fn parses_structured_trademark_card_and_marks_dropped_earlier_decision_resolved() {
        let assets = sample_assets();
        let old_award = BriefingMessageInput {
            id: 418,
            room_id: "460638359440960".to_string(),
            room_name: "TU 전략기획 SEO".to_string(),
            sender: "원영덕".to_string(),
            direction: "inbound".to_string(),
            msg_type: "text".to_string(),
            body: "🔴 [결정 요청] 2026년 11월분 제로랩 장기근속포상금 상계 포함 여부\n희망 의사결정 마감일: 2026/12/24(목) 12:00\nA안. 상계에서 제외 — 111,141,433원\n권고: A안 — 인센티브와 방향 같음".to_string(),
            msg_ts: 1798000000,
            attachments: vec![],
        };
        let tm_detail = BriefingMessageInput {
            id: 427,
            room_id: "460638359440960".to_string(),
            room_name: "TU 전략기획 SEO".to_string(),
            sender: "원영덕".to_string(),
            direction: "inbound".to_string(),
            msg_type: "text".to_string(),
            body: "🔴 [결정 요청] 상표 비용 지급일 2건\n가장 빠른 희망 의사결정 마감일: 2026/12/27(일) 18:00\n🔴 1. 필리핀 MARTH 상표 출원·등록비용 지급일\n최종 의사결정 마감일: 2027/1/22(금) 18:00\nA안. 12/28(월) 지급 — 비용 3,375,966원\n권고: B안 — 1월 정기결제일 지급\n🔴 2. 인도·태국·영국 상표 등록비용 지급일\nA안. 12/28(월) 지급 — 비용 1,760,000원\n권고: B안 — 12월 지출 방지".to_string(),
            msg_ts: 1798080000,
            attachments: vec![],
        };
        let latest_report = BriefingMessageInput {
            id: 399,
            room_id: "460638359440960".to_string(),
            room_name: "TU 전략기획 SEO".to_string(),
            sender: "원영덕".to_string(),
            direction: "inbound".to_string(),
            msg_type: "text".to_string(),
            body: "[2026/12/29(화) 진행상황 보고] 전략기획팀 원영덕\n\n🔴 결정 요청\n- 상표 비용 지급일 2건\n\n🟢 완료 보고\n- 현재 없음\n\n🔵 현황 보고\n- (주)제로네이트 의료기기1등급 허가 인원 세팅 검토\n- 2611 기공료 보고".to_string(),
            msg_ts: 1798542600,
            attachments: vec![],
        };
        let rooms = vec![BriefingRoomInput {
            room_id: "460638359440960".to_string(),
            room_name: "TU 전략기획 SEO".to_string(),
            platform: "kakao".to_string(),
            source: "live".to_string(),
            member_count: 4,
            unread_count: 0,
            room_note: String::new(),
            messages: vec![old_award, tm_detail, latest_report.clone()],
        }];

        let briefing = build_executive_briefing_deterministic(&rooms, &assets);
        assert_eq!(briefing.kpi.pending_decisions, 1, "dropped 12/23 award must be marked resolved");
        assert_eq!(briefing.decisions[0].title, "상표 비용 지급일 2건");
        assert_eq!(briefing.decisions[0].total_amount_label, "총 514만원");
        assert!(briefing.decisions[0].recommendation.contains("모두 B안"));
        assert!(briefing.ceo_digest_text.chars().count() < 520, "KakaoTalk digest must stay concise without truncation");
        assert!(briefing.ceo_digest_text.contains("총 514만원"));
        assert!(!briefing.ceo_digest_text.contains("111,141,433원"));

        let copilot = analyze_message_for_copilot(&latest_report, &[latest_report.clone()], &assets);
        assert!(copilot.citations.len() >= 3);
        assert!(copilot.plain_translation.contains("3,375,966원"));
    }

    #[test]
    fn strips_greeting_from_contents_decision_and_compresses_rank_wall() {
        let assets = sample_assets();
        let rooms = vec![BriefingRoomInput {
            room_id: "425978607184257".to_string(),
            room_name: "TU 3.0 브랜드 마케팅".to_string(),
            platform: "kakao".to_string(),
            source: "live".to_string(),
            member_count: 41,
            unread_count: 0,
            room_note: String::new(),
            messages: vec![
                BriefingMessageInput {
                    id: 81,
                    room_id: "425978607184257".to_string(),
                    room_name: "TU 3.0 브랜드 마케팅".to_string(),
                    sender: "박지인".to_string(),
                    direction: "inbound".to_string(),
                    msg_type: "text".to_string(),
                    body: "@J.1 바이럴팀 컨펌리스트 전달 드립니다!\n🔴 [결정 요청] 바이럴팀 6건".to_string(),
                    msg_ts: 1798517460,
                    attachments: vec![],
                },
                BriefingMessageInput {
                    id: 303,
                    room_id: "425978607184257".to_string(),
                    room_name: "TU 3.0 브랜드 마케팅".to_string(),
                    sender: "J.1".to_string(),
                    direction: "inbound".to_string(),
                    msg_type: "text".to_string(),
                    body: "모두 컨펌 완료".to_string(),
                    msg_ts: 1798529040,
                    attachments: vec![],
                },
                BriefingMessageInput {
                    id: 318,
                    room_id: "425978607184257".to_string(),
                    room_name: "TU 3.0 브랜드 마케팅".to_string(),
                    sender: "인영".to_string(),
                    direction: "inbound".to_string(),
                    msg_type: "text".to_string(),
                    body: "@J.1 컨텐츠팀 컨펌 부탁드릴 결정 요청 2건 보내드립니다!\n\n🔴 [결정 요청] 컨텐츠팀 2건\n가장 빠른 희망 의사결정 마감일: 2026/12/30(수) 18:00\n🔴 1. 박신영님 헬로제로 수정 영상\nA안. 그대로 승인 — 현재 영상 업로드\nB안. 수정 후 승인 — 댓글\n🔴 2. 미니컨텐츠 영상 2건 (노크, Look at)".to_string(),
                    msg_ts: 1798529580,
                    attachments: vec![],
                },
                BriefingMessageInput {
                    id: 375,
                    room_id: "425978607184257".to_string(),
                    room_name: "TU 3.0 브랜드 마케팅".to_string(),
                    sender: "손학재".to_string(),
                    direction: "inbound".to_string(),
                    msg_type: "text".to_string(),
                    body: "1) 12.29일 바비톡 상품 노출 순위 보고 드립니다.\n1. 제로네이트 ZERO\n11:00 - 10위(오가닉)\n19:00 - 2위(광고)".to_string(),
                    msg_ts: 1798539120,
                    attachments: vec![],
                },
            ],
        }];

        let briefing = build_executive_briefing_deterministic(&rooms, &assets);
        assert_eq!(briefing.kpi.pending_decisions, 1);
        assert_eq!(briefing.decisions[0].title, "컨텐츠팀 2건");
        assert!(!briefing.decisions[0].title.contains("@J.1"));
        assert!(!briefing.ceo_digest_text.contains("@J.1"));
        assert!(briefing.ceo_digest_text.contains("박신영님 헬로제로 수정본"));
    }

    #[test]
    fn extracts_notion_hex_id_from_app_notion_url() {
        let ids = extract_notion_hex_ids(
            "https://app.notion.com/p/43f7d303520581ec87f4de4a6abda328?source=copy_link",
            &[json!({"kind": "link", "url": "https://app.notion.com/p/4407d30352058123aea6ff1d1fff8e8d"})],
        );
        assert!(ids.contains(&"43f7d303520581ec87f4de4a6abda328".to_string()));
        assert!(ids.contains(&"4407d30352058123aea6ff1d1fff8e8d".to_string()));
    }

    #[test]
    fn detects_self_chat_safely() {
        assert!(is_self_chat_room("나와의 채팅 (내 계정)", 1, "kakao"));
        assert!(!is_self_chat_room("TU 전략기획 SEO", 4, "kakao"));
        assert!(!is_self_chat_room("나와의 채팅", 1, "telegram"));
    }
}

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
    pub status: String, // "overdue" | "pending" | "confirmed"
    pub title: String,
    pub summary: String,
    pub deadline_text: String,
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
    pub kind: String, // "결정" | "일정" | "지시" | "지표" | "현황" | "링크"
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
        // Also scan sliding 32-hex windows in path_part (handles slug-32hex)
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

/// Extracts Korean currency amounts like `3,375,966원`, `333,250원`, `1,760만원`.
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

fn extract_deadline_line(text: &str) -> String {
    for line in text.lines() {
        let l = line.trim();
        if l.contains("마감일")
            || l.contains("지급일:")
            || l.contains("까지")
            || l.starts_with("■ 일시")
            || l.starts_with("- 일정")
        {
            return l.chars().take(80).collect();
        }
    }
    String::new()
}

fn parse_ymd_from_text(text: &str) -> Option<String> {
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
    None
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

fn compress_rank_report(body: &str) -> String {
    let mut sections: Vec<String> = Vec::new();
    let mut platform = "";
    let mut product = String::new();
    let mut first_rank = String::new();
    let mut last_rank = String::new();

    let flush = |plat: &str,
                 prod: &mut String,
                 first: &mut String,
                 last: &mut String,
                 out: &mut Vec<String>| {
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
        }
        prod.clear();
        first.clear();
        last.clear();
    };

    for raw in body.lines() {
        let l = raw.trim();
        if l.contains("바비톡") {
            flush(platform, &mut product, &mut first_rank, &mut last_rank, &mut sections);
            platform = "[바비톡] ";
            continue;
        }
        if l.contains("강남언니") {
            flush(platform, &mut product, &mut first_rank, &mut last_rank, &mut sections);
            platform = "[강남언니] ";
            continue;
        }
        if (l.starts_with("1.") || l.starts_with("2.") || l.starts_with("3.") || l.starts_with("4."))
            && l.contains("제로네이트")
        {
            flush(platform, &mut product, &mut first_rank, &mut last_rank, &mut sections);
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
    flush(platform, &mut product, &mut first_rank, &mut last_rank, &mut sections);
    if sections.is_empty() {
        "바비톡 · 강남언니 상품 노출 순위 정기 보고".to_string()
    } else {
        sections.into_iter().take(6).collect::<Vec<_>>().join(" · ")
    }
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
    deadline: &str,
    amounts: &[String],
    missing: &[String],
    citations: &[EvidenceCitation],
) -> (String, String) {
    let amt_line = if amounts.is_empty() {
        "금액: 미기재 (담당자 확인 필요)".to_string()
    } else {
        format!("확인 금액: {}", amounts.join(" / "))
    };
    let dl_line = if deadline.is_empty() {
        "마감일: 미기재".to_string()
    } else {
        format!("일정/마감: {deadline}")
    };
    let src_line = if let Some(c) = citations.first() {
        format!("근거 문서: [{}] {}", c.source_label, c.title)
    } else {
        "근거 문서: 노션 미연결".to_string()
    };

    let ceo_brief = format!(
        "[대표님 결정 요청 요약 · {room_name}]\n• 안건: {title}\n• {amt_line}\n• {dl_line}\n• {src_line}\n• 확인 사항: 승인/보류 의사결정 요청드립니다."
    );

    let ask_items = if missing.is_empty() {
        "최종 추천안(A/B안)과 결제 예정일".to_string()
    } else {
        missing.join(", ")
    };
    let staff_followup = format!(
        "{sender}님, '{title}' 건 대표님 보고 전 확인 부탁드립니다.\n아래 항목을 한 줄로 보강해 주시면 바로 정리해 올리겠습니다.\n- 보강 필요: {ask_items}\n- 가능하면 관련 노션/시트 링크도 함께 부탁드립니다."
    );

    (ceo_brief, staff_followup)
}

/// Core deterministic real-time briefing builder (0 KRW, fast, reproducible, company-only citations).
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

    // Anchor "today" to the latest message date across favorite rooms (works accurately in both 2026-12-29 & live)
    let max_ts = rooms
        .iter()
        .flat_map(|r| r.messages.iter().map(|m| m.msg_ts))
        .max()
        .unwrap_or_else(|| Utc::now().timestamp());
    let anchor_ymd = format_kst_ymd(max_ts);

    for room in rooms {
        total_messages += room.messages.len();
        let mut msgs = room.messages.clone();
        msgs.sort_by_key(|m| (m.msg_ts, m.id));

        let last_activity_kst = msgs
            .last()
            .map(|m| format_kst_short(m.msg_ts))
            .unwrap_or_else(|| "-".to_string());

        let mut room_highlights: Vec<RoomHighlight> = Vec::new();
        let mut room_citations_map: BTreeMap<String, EvidenceCitation> = BTreeMap::new();
        let mut room_pending_decisions = 0usize;
        let mut room_has_schedule = false;
        let mut latest_rank_by_day: BTreeMap<String, &BriefingMessageInput> = BTreeMap::new();
        let mut latest_daily_report_idx: Option<usize> = None;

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
            if safe_body.contains("진행상황 보고") && safe_body.contains("현황 보고") {
                latest_daily_report_idx = Some(idx);
            }

            // 1. Check CEO confirmation after this message
            let later_ceo_confirm = msgs[idx + 1..].iter().find(|later| {
                (is_ceo_sender(&later.sender) || later.direction == "outbound")
                    && is_confirmation_reply(&later.body)
                    && (later.msg_ts - m.msg_ts).abs() <= 48 * 3600
            });

            // 2. Extract Decisions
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
                    let key = format!("{}::{}", room.room_id, normalize_topic_key(&dl));
                    let cits = match_company_citations(&dl, &m.attachments, assets, true, 3);
                    for c in &cits {
                        room_citations_map.insert(c.asset_public_id.clone(), c.clone());
                        all_citations_map.insert(c.asset_public_id.clone(), c.clone());
                    }
                    let mut amounts = extract_krw_amounts(&dl);
                    let mut enriched_from_notion = false;
                    for c in &cits {
                        for a in extract_krw_amounts(&c.title) {
                            if !amounts.contains(&a) {
                                amounts.push(a);
                                enriched_from_notion = true;
                            }
                        }
                    }
                    amounts.truncate(3);

                    let mut missing = Vec::new();
                    if extract_krw_amounts(&dl).is_empty() {
                        if enriched_from_notion {
                            missing.push("카톡 본문 금액 미기재 (노션 근거에서 보완)".to_string());
                        } else {
                            missing.push("금액 미기재".to_string());
                        }
                    }
                    if extract_deadline_line(&dl).is_empty() {
                        missing.push("마감일 미기재".to_string());
                    }
                    missing.push("선택지(A/B안) 미기재".to_string());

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
                        for a in amounts {
                            if existing.amounts.len() < 3 && !existing.amounts.contains(&a) {
                                existing.amounts.push(a);
                            }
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
                            format!("{} — 노션 연결: {}", dl, titles.join(" / "))
                        } else {
                            dl.clone()
                        };
                        let (ceo_d, staff_d) = build_decision_drafts(
                            &room.room_name,
                            &m.sender,
                            &dl,
                            "",
                            &amounts,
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
                                title: dl.clone(),
                                summary: summary_txt,
                                deadline_text: String::new(),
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
                let first_meaningful = safe_body
                    .lines()
                    .map(str::trim)
                    .find(|l| {
                        !l.is_empty()
                            && !l.starts_with("http")
                            && !l.starts_with("──")
                            && (l.contains("결정 요청") || !l.starts_with('@'))
                    })
                    .or_else(|| safe_body.lines().map(str::trim).find(|l| !l.is_empty()))
                    .unwrap_or("결정 요청");
                let title: String = first_meaningful
                    .replace("🔴 [결정 요청]", "")
                    .replace("🔴 결정 요청", "")
                    .trim()
                    .chars()
                    .take(72)
                    .collect();
                let title = if title.is_empty() {
                    "결정 요청 건".to_string()
                } else {
                    title
                };
                let key = format!("{}::{}", room.room_id, normalize_topic_key(&title));
                let cits = match_company_citations(&safe_body, &m.attachments, assets, true, 4);
                for c in &cits {
                    room_citations_map.insert(c.asset_public_id.clone(), c.clone());
                    all_citations_map.insert(c.asset_public_id.clone(), c.clone());
                }
                let deadline = extract_deadline_line(&safe_body);
                let mut amounts = extract_krw_amounts(&safe_body);
                for c in &cits {
                    for a in extract_krw_amounts(&c.title) {
                        if !amounts.contains(&a) {
                            amounts.push(a);
                        }
                    }
                }
                amounts.truncate(3);
                let mut missing = Vec::new();
                if amounts.is_empty() && (safe_body.contains("비용") || safe_body.contains("지급") || safe_body.contains("정산")) {
                    missing.push("금액 미기재".to_string());
                }
                if deadline.is_empty() {
                    missing.push("희망 마감일 미기재".to_string());
                }
                if !safe_body.contains("http") && cits.is_empty() {
                    missing.push("근거 노션 링크 미첨부".to_string());
                }

                let is_overdue = parse_ymd_from_text(&deadline)
                    .map(|d| d < anchor_ymd)
                    .unwrap_or(false);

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
                } else if is_overdue {
                    ("overdue".to_string(), String::new())
                } else {
                    ("pending".to_string(), String::new())
                };

                let detail_summary: String = safe_body
                    .lines()
                    .map(str::trim)
                    .filter(|l| {
                        !l.is_empty()
                            && !l.starts_with("──")
                            && !l.starts_with("http")
                            && !l.contains("긴급도:")
                            && !l.contains("중요도:")
                    })
                    .take(3)
                    .collect::<Vec<_>>()
                    .join(" · ")
                    .chars()
                    .take(200)
                    .collect();

                if let Some(existing) = all_decisions_map.get_mut(&key) {
                    existing.repeat_count += 1;
                    if m.msg_ts >= existing.seen_ts {
                        existing.seen_ts = m.msg_ts;
                        existing.source_msg_id = m.id;
                        existing.seen_at_kst = format_kst_short(m.msg_ts);
                    }
                    if existing.deadline_text.is_empty() && !deadline.is_empty() {
                        existing.deadline_text = deadline;
                    }
                    if existing.summary.len() < detail_summary.len() {
                        existing.summary = detail_summary;
                    }
                    for a in amounts {
                        if existing.amounts.len() < 3 && !existing.amounts.contains(&a) {
                            existing.amounts.push(a);
                        }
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
                    if status == "overdue" && existing.status == "pending" {
                        existing.status = "overdue".to_string();
                    }
                } else {
                    let (ceo_d, staff_d) = build_decision_drafts(
                        &room.room_name,
                        &m.sender,
                        &title,
                        &deadline,
                        &amounts,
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
                            status,
                            title,
                            summary: detail_summary,
                            deadline_text: deadline,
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

            // 3. Extract Schedules & Meetings
            let is_meeting_notice = safe_body.contains("■ 미팅명")
                || safe_body.contains("■ 일시")
                || safe_body.contains("데이터회의 일정")
                || safe_body.contains("대면 보고 일정")
                || safe_body.contains("대면 계약 일정")
                || (safe_body.contains("2027년 1월") && (safe_body.contains("일정") || safe_body.contains("시")));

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
                        .take(64)
                        .collect();
                }
                if m_when.is_empty() {
                    m_when = extract_deadline_line(&safe_body);
                }
                let s_key = format!("{}::{}", normalize_topic_key(&m_title), m_when);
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
                            if m_when.is_empty() {
                                format_kst_short(m.msg_ts)
                            } else {
                                m_when.clone()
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

            // 4. Extract DB / Ad Spend & CEO Directives
            if safe_body.contains("DB 유입 보고") || (safe_body.contains("광고비") && safe_body.contains("DB")) {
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
                    status_tone: "info".to_string(),
                });
                room_highlights.push(RoomHighlight {
                    kind: "지표".to_string(),
                    text: summary_line.chars().take(110).collect(),
                    time_kst: format_kst_short(m.msg_ts),
                    source_msg_id: m.id,
                });
            }

            if is_ceo_sender(&m.sender)
                && (safe_body.contains("무조건")
                    || safe_body.contains("이중정산")
                    || safe_body.contains("이중 청구")
                    || safe_body.contains("진행상황 공유 부탁")
                    || safe_body.contains("진행할게요"))
            {
                let snippet: String = safe_body.replace('\n', " ").chars().take(130).collect();
                marketing_signals.push(MarketingSignal {
                    kind: "directive".to_string(),
                    room_id: room.room_id.clone(),
                    room_name: room.room_name.clone(),
                    source_msg_id: m.id,
                    time_kst: format_kst_short(m.msg_ts),
                    title: format!("대표 지시 ({})", m.sender),
                    detail: snippet.clone(),
                    status_tone: "warn".to_string(),
                });
                room_highlights.push(RoomHighlight {
                    kind: "지시".to_string(),
                    text: snippet,
                    time_kst: format_kst_short(m.msg_ts),
                    source_msg_id: m.id,
                });
            }

            // 5. Dev QA / Web launch watch items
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
                        text: txt.chars().take(100).collect(),
                        time_kst: format_kst_short(m.msg_ts),
                        source_msg_id: m.id,
                    });
                }
            }
        }

        // Compress hourly rank walls into ONLY the latest snapshot per day!
        if let Some((_day, latest_rank_msg)) = latest_rank_by_day.iter().next_back() {
            let compressed = compress_rank_report(&scrub_inline_phi(&latest_rank_msg.body));
            marketing_signals.push(MarketingSignal {
                kind: "ranking".to_string(),
                room_id: room.room_id.clone(),
                room_name: room.room_name.clone(),
                source_msg_id: latest_rank_msg.id,
                time_kst: format_kst_short(latest_rank_msg.msg_ts),
                title: "바비톡 · 강남언니 최신 노출 순위 (최종 압축)".to_string(),
                detail: compressed.clone(),
                status_tone: "good".to_string(),
            });
            room_highlights.push(RoomHighlight {
                kind: "지표".to_string(),
                text: compressed.chars().take(120).collect(),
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
                    format!("근거 문서 연결: [{}] {}", first.source_label, first.title)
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
                if d.status != "confirmed" {
                    room_pending_decisions += 1;
                }
                room_highlights.insert(
                    0,
                    RoomHighlight {
                        kind: if d.status == "confirmed" {
                            "컨펌됨".to_string()
                        } else {
                            "결정".to_string()
                        },
                        text: format!(
                            "{}{}",
                            d.title,
                            if !d.amounts.is_empty() {
                                format!(" ({})", d.amounts.join("·"))
                            } else {
                                String::new()
                            }
                        ),
                        time_kst: d.seen_at_kst.clone(),
                        source_msg_id: d.source_msg_id,
                    },
                );
            }
        }

        // Ensure every room has citations even if messages were general discussion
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

        // Ensure room_highlights has at least the latest meaningful message if sparse
        if room_highlights.is_empty() {
            for m in msgs.iter().rev().filter(|m| !is_system_noise(&m.body)).take(3) {
                room_highlights.push(RoomHighlight {
                    kind: "현황".to_string(),
                    text: scrub_inline_phi(&m.body)
                        .replace('\n', " ")
                        .chars()
                        .take(110)
                        .collect(),
                    time_kst: format_kst_short(m.msg_ts),
                    source_msg_id: m.id,
                });
            }
        }
        // Sort room highlights so pending decisions lead, confirmed decisions trail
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
        let top_src_hint = room_cits
            .first()
            .map(|c| format!("\n• 근거 문서: [{}] {}", c.source_label, c.title))
            .unwrap_or_default();
        let hl_bullets: String = room_highlights
            .iter()
            .take(3)
            .map(|h| format!("• [{}] {}", h.kind, h.text))
            .collect::<Vec<_>>()
            .join("\n");

        let report_supplement_draft = format!(
            "[{} 핵심 요약 보고]\n{}{}",
            room.room_name, hl_bullets, top_src_hint
        );
        let staff_followup_draft = format!(
            "[{} 확인 요청]\n최근 보고 건 관련 아래 사항을 한 줄로 보강 부탁드립니다.\n1) 대표님 결정이 필요한 핵심 선택지(A/B안) 및 금액\n2) 희망 마감일 및 관련 노션 문서 링크",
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

    // Sort decisions: overdue -> pending -> confirmed, newest timestamp first!
    let mut decisions: Vec<DecisionItem> = all_decisions_map.into_values().collect();
    decisions.sort_by(|a, b| {
        let rank = |s: &str| match s {
            "overdue" => 0,
            "pending" => 1,
            _ => 2,
        };
        rank(&a.status)
            .cmp(&rank(&b.status))
            .then_with(|| b.seen_ts.cmp(&a.seen_ts))
            .then_with(|| b.source_msg_id.cmp(&a.source_msg_id))
    });

    // Sort room cards: action -> watch -> calm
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

    let pending_decisions = decisions.iter().filter(|d| d.status != "confirmed").count();
    let overdue_decisions = decisions.iter().filter(|d| d.status == "overdue").count();
    let all_citations: Vec<EvidenceCitation> = all_citations_map.into_values().collect();

    let headline = format!(
        "즐겨찾기 {}개 방 실시간 요약 · 대표 결정 필요 {}건{} · 예정 일정 {}건 · 노션/시트 근거 {}건 연결",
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
        &format_kst_full_now(),
        rooms.len(),
        &decisions,
        &schedules,
        &marketing_signals,
        &all_citations,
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

fn build_ceo_digest_text(
    generated_at: &str,
    room_count: usize,
    decisions: &[DecisionItem],
    schedules: &[ScheduleItem],
    signals: &[MarketingSignal],
    citations: &[EvidenceCitation],
) -> String {
    let mut lines = vec![
        format!("[MOA 실시간 대표 브리핑 · {generated_at}]"),
        format!("대상: 즐겨찾기 핵심 {room_count}개 방"),
        String::new(),
    ];

    let pending: Vec<&DecisionItem> = decisions
        .iter()
        .filter(|d| d.status != "confirmed")
        .collect();
    lines.push(format!("■ 대표님 결정 필요 ({}건)", pending.len()));
    if pending.is_empty() {
        lines.push("- 현재 미결정 항목 없음".to_string());
    } else {
        for (i, d) in pending.iter().take(5).enumerate() {
            let amt = if d.amounts.is_empty() {
                String::new()
            } else {
                format!(" [{}]", d.amounts.join(" / "))
            };
            let rep = if d.repeat_count > 1 {
                format!(" ({}회 반복 보고)", d.repeat_count)
            } else {
                String::new()
            };
            lines.push(format!("{}. [{}] {}{}{}", i + 1, d.room_name, d.title, amt, rep));
            if let Some(c) = d.citations.first() {
                lines.push(format!("   └ 근거({}): {}", c.source_label, c.title));
            }
        }
    }

    lines.push(String::new());
    lines.push(format!("■ 다가오는 일정 · 마감 ({}건)", schedules.len()));
    if schedules.is_empty() {
        lines.push("- 등록된 예정 일정 없음".to_string());
    } else {
        for s in schedules.iter().take(4) {
            let loc = if s.location.is_empty() {
                String::new()
            } else {
                format!(" · {}", s.location)
            };
            lines.push(format!("- {} ({}{}) [{}]", s.title, s.when_text, loc, s.room_name));
        }
    }

    if !signals.is_empty() {
        lines.push(String::new());
        lines.push("■ 마케팅 · 운영 핵심 변동".to_string());
        for sig in signals.iter().take(4) {
            lines.push(format!("- {}: {}", sig.title, sig.detail));
        }
    }

    if !citations.is_empty() {
        lines.push(String::new());
        lines.push(format!("■ 연결된 사내 근거 문서 ({}건)", citations.len()));
        for c in citations.iter().take(5) {
            lines.push(format!("- [{}] {}", c.source_label, c.title));
        }
    }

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
}

/// Builds a compact, PHI-scrubbed prompt context for Gemini Flash editorial polish.
pub fn build_gemini_briefing_prompt_context(payload: &ExecutiveBriefingPayload) -> String {
    let mut ctx = format!(
        "기준 시각: {} | 즐겨찾기 방 {}개 | 결정 필요 {}건 | 일정 {}건\n\n[결정 필요 목록]\n",
        payload.generated_at_kst,
        payload.favorite_room_count,
        payload.kpi.pending_decisions,
        payload.kpi.upcoming_schedules
    );
    for d in payload.decisions.iter().take(6) {
        let srcs: Vec<&str> = d.citations.iter().take(2).map(|c| c.title.as_str()).collect();
        ctx.push_str(&format!(
            "- id={} | 방={} | 상태={} | 제목={} | 금액={:?} | 마감={} | 근거={:?}\n",
            d.id, d.room_name, d.status, d.title, d.amounts, d.deadline_text, srcs
        ));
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

    // If this is a multi-line daily report, run line-by-line grounding so EACH bullet picks up its exact Notion doc!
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
                "'{}' → 노션/시트 근거: [{}] {}",
                line, first.source_label, first.title
            ));
        }
    }
    if !all_amounts.is_empty() {
        detected_facts.push(format!("확인된 금액: {}", all_amounts.join(" / ")));
    }
    // Check if an earlier message in the same room gave fuller context on the same topic
    if let Some(earlier) = room_context.iter().rev().find(|m| {
        m.id != target.id
            && m.msg_ts < target.msg_ts
            && dec_lines
                .iter()
                .any(|d| m.body.contains(d.trim()) && m.body.len() > safe_body.len())
    }) {
        detected_facts.push(format!(
            "이전 대화({})에 상세 내역 존재: {}",
            format_kst_short(earlier.msg_ts),
            scrub_inline_phi(&earlier.body)
                .replace('\n', " ")
                .chars()
                .take(90)
                .collect::<String>()
        ));
    }

    let mut missing_info = Vec::new();
    if is_decision && msg_amounts.is_empty() {
        if !all_amounts.is_empty() {
            missing_info.push("메시지 본문에 금액 미기재 (노션 근거에서 자동 확인됨)".to_string());
        } else {
            missing_info.push("비용·금액 수치 미기재".to_string());
        }
    }
    if is_decision && extract_deadline_line(&safe_body).is_empty() {
        missing_info.push("희망 의사결정 마감일·지급 기한 미기재".to_string());
    }
    if is_decision && !safe_body.contains("A안") && !safe_body.contains("안)") && !safe_body.contains("옵션") {
        missing_info.push("대표님 선택지(A/B안 · 추천안) 미기재".to_string());
    }
    if safe_body.contains("검토") && !safe_body.contains("까지") {
        missing_info.push("'검토 중' 항목의 완료 목표일·담당자 미기재".to_string());
    }
    if !safe_body.contains("http") && citations.is_empty() {
        missing_info.push("근거 노션/시트 링크 미첨부".to_string());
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
            parts.push(format!("대표님 결정이 필요한 항목은 '{}'입니다{}.", dec_titles, amt_hint));
        }
        if !status_lines.is_empty() {
            parts.push(format!(
                "진행 현황 {}건이 보고되었으며, 사내 노션/시트 근거 {}건과 자동 연결되었습니다.",
                status_lines.len(),
                citations.len()
            ));
        }
        parts.join(" ")
    } else if is_rank_report(&safe_body) {
        format!("순위 보고 압축 결과: {}", compress_rank_report(&safe_body))
    } else if !citations.is_empty() {
        format!(
            "{}님이 공유한 내용이며, 사내 근거 문서 '{}'(외 {}건)와 연결됩니다.",
            target.sender,
            citations[0].title,
            citations.len().saturating_sub(1)
        )
    } else {
        format!(
            "{}님의 메시지입니다. 핵심 결론·금액·마감일을 보강해 대표님께 전달하면 의사결정 속도가 빨라집니다.",
            target.sender
        )
    };

    let mut expected_ceo_questions = Vec::new();
    if is_decision {
        expected_ceo_questions.push("총 지급/집행 금액과 마감 기한이 정확히 언제인가요?".to_string());
        expected_ceo_questions.push("실무 추천안(승인 시 리스크·보류 시 영향)은 무엇인가요?".to_string());
    }
    if safe_body.contains("검토") {
        expected_ceo_questions.push("단순 '검토'가 아니라 언제까지 어떤 기준으로 결론을 낼 예정인가요?".to_string());
    }
    if safe_body.contains("기공료") || safe_body.contains("2611") {
        expected_ceo_questions.push("전월 대비 증감 사유와 제로랩 상계 항목 확정 여부는 확인되었나요?".to_string());
    }
    if expected_ceo_questions.is_empty() {
        expected_ceo_questions.push("이 건으로 대표님이 지금 바로 결정하거나 승인해야 할 항목이 있나요?".to_string());
    }

    let mut supp_lines = vec![format!(
        "[{} 보강 보고 · 원문 기준: {}]",
        target.room_name, target.sender
    )];
    supp_lines.push(format!("• 핵심 요약: {plain_translation}"));
    if !all_amounts.is_empty() {
        supp_lines.push(format!("• 확인 금액: {}", all_amounts.join(" / ")));
    }
    for c in citations.iter().take(3) {
        supp_lines.push(format!("• 근거({}): {}", c.source_label, c.title));
    }
    supp_lines.push("• 요청 사항: 위 내용 기준으로 승인/진행 방향 확인 부탁드립니다.".to_string());

    let missing_bullet = if missing_info.is_empty() {
        "관련 노션 링크 및 최종 추천안".to_string()
    } else {
        missing_info.join(" / ")
    };
    let staff_followup_draft = format!(
        "{}님, 방금 올려주신 보고 건 대표님 공유 전 빠르게 확인 부탁드립니다.\n- 보강 요청: {}\n- 확인해 주시면 깔끔하게 요약해서 대표님께 바로 전달드리겠습니다.",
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
    fn grounds_cryptic_trademark_decision_to_exact_notion_pages_and_amounts() {
        let assets = sample_assets();
        let msg = BriefingMessageInput {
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
            messages: vec![msg.clone()],
        }];

        let briefing = build_executive_briefing_deterministic(&rooms, &assets);
        assert_eq!(briefing.kpi.pending_decisions, 1);
        assert_eq!(briefing.decisions[0].title, "상표 비용 지급일 2건");
        assert!(
            briefing.decisions[0].amounts.contains(&"3,375,966원".to_string()),
            "should enrich MARTH trademark amount from Notion citation"
        );
        assert!(
            briefing.decisions[0].amounts.contains(&"1,760,000원".to_string()),
            "should enrich India/Thailand/UK amount from Notion citation"
        );
        assert!(briefing.decisions[0].citations.len() >= 2);
        assert!(briefing.decisions[0].citations[0]
            .external_url
            .starts_with("https://www.notion.so/"));

        let copilot = analyze_message_for_copilot(&msg, &[msg.clone()], &assets);
        assert!(copilot.citations.len() >= 3);
        assert!(copilot.plain_translation.contains("3,375,966원"));
    }

    #[test]
    fn compresses_hourly_rank_wall_and_tracks_confirmed_vs_unconfirmed_decisions() {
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
                    body: "@J.1 컨텐츠팀 컨펌 부탁드릴 결정 요청 2건 보내드립니다!\n🔴 [결정 요청] 컨텐츠팀 2건\n가장 빠른 희망 의사결정 마감일: 2026/12/30(수) 18:00".to_string(),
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
        assert_eq!(briefing.decisions.len(), 2);
        assert_eq!(briefing.decisions[0].status, "pending");
        assert!(briefing.decisions[0].title.contains("컨텐츠팀"));
        assert_eq!(briefing.decisions[1].status, "confirmed");
        assert!(briefing
            .marketing_signals
            .iter()
            .any(|s| s.kind == "ranking" && s.detail.contains("10위(오가닉)→2위(광고)")));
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

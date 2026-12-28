#![forbid(unsafe_code)]

use std::collections::{BTreeSet, HashMap};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::sensitive::scan_text_sensitive;

pub const CANONICAL_TOPICS: &[(&str, &str)] = &[
    ("lab_fee", "기공료 · 외주"),
    ("revenue", "매출 · 수납"),
    ("material_cost", "재료 · 구매"),
    ("marketing", "마케팅 · DB"),
    ("consult_crm", "상담 · 동의율"),
    ("hr_payroll", "인사 · 인건비"),
    ("finance_cash", "자금 · 미수 · 손익"),
    ("handover_sop", "인수인계 · 매뉴얼"),
];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProfiledColumn {
    pub sheet_or_section: String,
    pub col_ordinal: i32,
    pub col_name: String,
    pub normalized_metric: String,
    pub data_type: String,
    pub unit_hint: String,
    pub sample_values: Value,
}

#[derive(Debug, Clone)]
pub struct ProfiledTable {
    pub headers: Vec<String>,
    pub data_rows: Vec<Vec<String>>,
    pub total_rows: Vec<Vec<String>>,
    pub columns: Vec<ProfiledColumn>,
    pub plain_text: String,
    pub period_months: Vec<String>,
    pub topic_tags: Vec<String>,
    pub sensitivity_flags: HashMap<&'static str, usize>,
}

fn is_valid_ym(year: u32, month: u32) -> bool {
    (2018..=2030).contains(&year) && (1..=12).contains(&month)
}

fn parse_ascii_digits(bytes: &[u8]) -> Option<u32> {
    if bytes.is_empty() || !bytes.iter().all(u8::is_ascii_digit) {
        return None;
    }
    std::str::from_utf8(bytes).ok()?.parse::<u32>().ok()
}

pub fn extract_period_months(text: &str) -> Vec<String> {
    let mut set = BTreeSet::new();
    let bytes = text.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;

    while i < len {
        // Pattern 1: YYYY-MM / YYYY.MM / YYYY/MM / YYYYMM
        if i + 6 <= len && bytes[i..i + 4].iter().all(u8::is_ascii_digit) {
            let prev_digit = i > 0 && bytes[i - 1].is_ascii_digit();
            if !prev_digit {
                if let Some(year) = parse_ascii_digits(&bytes[i..i + 4]) {
                    if (2018..=2030).contains(&year) {
                        // YYYY-MM / YYYY.MM / YYYY/MM (1 or 2 digit month)
                        if i + 6 <= len && matches!(bytes[i + 4], b'-' | b'.' | b'/') {
                            let m_start = i + 5;
                            let mut m_end = m_start;
                            while m_end < len && m_end < m_start + 2 && bytes[m_end].is_ascii_digit()
                            {
                                m_end += 1;
                            }
                            let next_digit = m_end < len && bytes[m_end].is_ascii_digit();
                            if !next_digit && m_end > m_start {
                                if let Some(month) = parse_ascii_digits(&bytes[m_start..m_end]) {
                                    if is_valid_ym(year, month) {
                                        set.insert(format!("{year:04}-{month:02}"));
                                    }
                                }
                            }
                        } else if i + 6 <= len && bytes[i + 4..i + 6].iter().all(u8::is_ascii_digit)
                        {
                            // YYYYMM (not followed by more digits unless YYYYMMDD)
                            let after = i + 6;
                            let ok_boundary = after == len
                                || !bytes[after].is_ascii_digit()
                                || (after + 2 <= len
                                    && bytes[after..after + 2].iter().all(u8::is_ascii_digit)
                                    && (after + 2 == len || !bytes[after + 2].is_ascii_digit()));
                            if ok_boundary {
                                if let Some(month) = parse_ascii_digits(&bytes[i + 4..i + 6]) {
                                    if is_valid_ym(year, month) {
                                        set.insert(format!("{year:04}-{month:02}"));
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        i += 1;
    }

    // Pattern 2: Korean "2025년 3월", "25년 3월", "'25.03", "'25.3"
    let chars: Vec<char> = text.chars().collect();
    for idx in 0..chars.len() {
        // '25년 3월 / 2025년 3월
        if chars[idx] == '년' {
            let mut y_end = idx;
            while y_end > 0 && chars[y_end - 1].is_whitespace() {
                y_end -= 1;
            }
            let mut y_start = y_end;
            while y_start > 0 && chars[y_start - 1].is_ascii_digit() {
                y_start -= 1;
            }
            let y_str: String = chars[y_start..y_end].iter().collect();
            if let Ok(raw_y) = y_str.parse::<u32>() {
                let year = if y_str.len() == 2 && (18..=30).contains(&raw_y) {
                    2000 + raw_y
                } else if y_str.len() == 4 && (2018..=2030).contains(&raw_y) {
                    raw_y
                } else {
                    0
                };
                if year > 0 {
                    let mut m_pos = idx + 1;
                    while m_pos < chars.len() && chars[m_pos].is_whitespace() {
                        m_pos += 1;
                    }
                    let m_start = m_pos;
                    while m_pos < chars.len() && chars[m_pos].is_ascii_digit() {
                        m_pos += 1;
                    }
                    if m_pos < chars.len() && chars[m_pos] == '월' && m_pos > m_start {
                        let m_str: String = chars[m_start..m_pos].iter().collect();
                        if let Ok(month) = m_str.parse::<u32>() {
                            if is_valid_ym(year, month) {
                                set.insert(format!("{year:04}-{month:02}"));
                            }
                        }
                    }
                }
            }
        }
        // '25.03 or '25.3
        if chars[idx] == '\'' && idx + 4 < chars.len() {
            if chars[idx + 1].is_ascii_digit()
                && chars[idx + 2].is_ascii_digit()
                && matches!(chars[idx + 3], '.' | '-' | '/')
            {
                let y2: u32 = format!("{}{}", chars[idx + 1], chars[idx + 2])
                    .parse()
                    .unwrap_or(0);
                if (18..=30).contains(&y2) {
                    let mut m_end = idx + 4;
                    while m_end < chars.len() && m_end < idx + 6 && chars[m_end].is_ascii_digit() {
                        m_end += 1;
                    }
                    if m_end > idx + 4
                        && (m_end == chars.len() || !chars[m_end].is_ascii_digit())
                    {
                        let m_str: String = chars[idx + 4..m_end].iter().collect();
                        if let Ok(month) = m_str.parse::<u32>() {
                            if is_valid_ym(2000 + y2, month) {
                                set.insert(format!("{:04}-{month:02}", 2000 + y2));
                            }
                        }
                    }
                }
            }
        }
    }

    set.into_iter().collect()
}

pub fn period_bounds(months: &[String]) -> (String, String) {
    match (months.first(), months.last()) {
        (Some(a), Some(b)) => (a.clone(), b.clone()),
        _ => (String::new(), String::new()),
    }
}

pub fn classify_topics(text: &str) -> Vec<String> {
    let low = text.to_ascii_lowercase();
    let mut scored: Vec<(usize, usize, &'static str)> = Vec::new();
    let rules: &[(&str, &[&str])] = &[
        ("lab_fee", &["기공료", "기공비", "외주기공", "기공소", "기공물", "치과기공", "lab_fee", "dental_lab"]),
        ("revenue", &["매출", "수납", "실수납", "비급여", "급여매출", "진료수입", "일일마감", "월마감", "revenue"]),
        ("material_cost", &["재료비", "의약품", "임플란트", "소모품", "발주", "재고", "재료단가", "매입단가", "구매단가", "material"]),
        ("marketing", &["마케팅", "광고비", "매체비", "유입", "신환", "db단가", "db 단가", "리드", "cpa", "cpl", "cpc", "roas", "네이버", "메타"]),
        ("consult_crm", &["상담", "동의율", "치료계획", "미동의", "리콜", "노쇼", "예약", "consult"]),
        ("hr_payroll", &["인건비", "급여", "인사", "채용", "근태", "조직도", "연차", "payroll"]),
        ("finance_cash", &["손익", "영업이익", "ebitda", "자금일보", "현금흐름", "미수금", "세금계산서", "지출결의", "예산", "cash"]),
        ("handover_sop", &["인수인계", "매뉴얼", "프로세스", "가이드", "규정", "회의록", "업무분장", "handover"]),
    ];
    for (idx, (tag, kws)) in rules.iter().enumerate() {
        let hits = kws
            .iter()
            .filter(|kw| text.contains(**kw) || low.contains(**kw))
            .count();
        if hits > 0 {
            scored.push((hits, idx, *tag));
        }
    }
    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    scored.into_iter().map(|(_, _, tag)| tag.to_string()).collect()
}

pub fn normalize_column_metric(col_name: &str) -> &'static str {
    let low = col_name.to_ascii_lowercase();
    if col_name.contains("기공") || low.contains("lab_fee") {
        return "lab_fee";
    }
    if col_name.contains("매출") || col_name.contains("수납") || low.contains("revenue") {
        return "revenue";
    }
    if col_name.contains("재료") || col_name.contains("임플란트") {
        return "material_cost";
    }
    if col_name.contains("광고") || col_name.contains("마케팅") || low.contains("cpa") || low.contains("roas") {
        return "marketing";
    }
    if col_name.contains("동의") || col_name.contains("상담") || col_name.contains("노쇼") {
        return "consult_crm";
    }
    if col_name.contains("인건비") || col_name.contains("급여") {
        return "hr_payroll";
    }
    if col_name.contains("미수") || col_name.contains("손익") || col_name.contains("현금") {
        return "finance_cash";
    }
    if col_name.contains("일자") || col_name.contains("날짜") || col_name.contains("연월") || col_name.contains("기준월") || low.contains("date") || low.contains("month") {
        return "period";
    }
    if col_name.contains("지점") || col_name.contains("사업장") || low.contains("branch") || low.contains("entity") {
        return "entity";
    }
    ""
}

pub fn detect_unit_hint(col_name: &str, samples: &[String]) -> &'static str {
    if col_name.contains("억원") || col_name.contains("(억)") {
        return "KRW_100M";
    }
    if col_name.contains("백만원") {
        return "KRW_1M";
    }
    if col_name.contains("만원") {
        return "KRW_10K";
    }
    if col_name.contains("율") || col_name.contains('%') || samples.iter().any(|s| s.trim().ends_with('%')) {
        return "PCT";
    }
    if col_name.contains("금액")
        || col_name.contains("료")
        || col_name.contains("비")
        || col_name.contains("매출")
        || col_name.contains("수납")
        || col_name.contains("(원)")
        || samples.iter().any(|s| s.contains('원'))
    {
        return "KRW";
    }
    if col_name.contains("건수") || col_name.contains("명") || col_name.contains("수") {
        return "COUNT";
    }
    ""
}

pub fn infer_data_type(samples: &[String]) -> &'static str {
    let non_empty: Vec<&str> = samples.iter().map(|s| s.trim()).filter(|s| !s.is_empty()).collect();
    if non_empty.is_empty() {
        return "text";
    }
    let numeric_count = non_empty
        .iter()
        .filter(|s| {
            let cleaned: String = s
                .chars()
                .filter(|c| !matches!(c, ',' | ' ' | '₩' | '원' | '%'))
                .collect();
            !cleaned.is_empty() && cleaned.parse::<f64>().is_ok()
        })
        .count();
    if numeric_count * 2 >= non_empty.len() {
        return "number";
    }
    let date_count = non_empty
        .iter()
        .filter(|s| !extract_period_months(s).is_empty())
        .count();
    if date_count * 2 >= non_empty.len() {
        return "date";
    }
    "text"
}

fn is_summary_row(row: &[String]) -> bool {
    let first_non_empty = row.iter().map(|s| s.trim()).find(|s| !s.is_empty()).unwrap_or("");
    let low = first_non_empty.to_ascii_lowercase();
    matches!(
        first_non_empty,
        "합계" | "총계" | "소계" | "전체 합계" | "누계"
    ) || matches!(low.as_str(), "total" | "grand total" | "subtotal" | "sum")
        || first_non_empty.starts_with("합계(")
        || first_non_empty.starts_with("총계(")
}

fn non_empty_count(row: &[String]) -> usize {
    row.iter().filter(|c| !c.trim().is_empty()).count()
}

pub fn profile_2d_table(sheet_name: &str, raw_rows: &[Vec<String>]) -> ProfiledTable {
    if raw_rows.is_empty() {
        return ProfiledTable {
            headers: Vec::new(),
            data_rows: Vec::new(),
            total_rows: Vec::new(),
            columns: Vec::new(),
            plain_text: String::new(),
            period_months: Vec::new(),
            topic_tags: Vec::new(),
            sensitivity_flags: HashMap::new(),
        };
    }

    // Find header row in first 8 rows (skip leading single-cell title / blank rows, prefer non-numeric text rows)
    let scan_limit = raw_rows.len().min(8);
    let mut header_idx = 0usize;
    let mut best_score = 0usize;
    for (idx, row) in raw_rows[..scan_limit].iter().enumerate() {
        let nec = non_empty_count(row);
        let num_cnt = row
            .iter()
            .filter(|c| {
                let t = c.trim().replace(',', "");
                !t.is_empty() && t.parse::<f64>().is_ok()
            })
            .count();
        if nec >= 2 && num_cnt == 0 && nec > best_score {
            best_score = nec;
            header_idx = idx;
        }
    }
    if best_score == 0 {
        for (idx, row) in raw_rows[..scan_limit].iter().enumerate() {
            let nec = non_empty_count(row);
            if nec >= 2 && nec > best_score {
                best_score = nec;
                header_idx = idx;
            }
        }
    }
    if best_score == 0 {
        header_idx = 0;
    }

    let mut headers: Vec<String> = raw_rows[header_idx]
        .iter()
        .enumerate()
        .map(|(idx, s)| {
            let t = s.trim();
            if t.is_empty() {
                format!("col_{}", idx + 1)
            } else {
                t.to_string()
            }
        })
        .collect();

    let mut body_start = header_idx + 1;
    // Detect 2-row merged header if next row has no pure numeric cells and shares text labels
    if body_start < raw_rows.len() {
        let next_row = &raw_rows[body_start];
        let next_non_empty = non_empty_count(next_row);
        let has_numbers = next_row.iter().any(|c| {
            let t = c.trim().replace(',', "");
            !t.is_empty() && t.parse::<f64>().is_ok()
        });
        if next_non_empty >= 2 && !has_numbers && next_row.len() >= 2 {
            let width = headers.len().max(next_row.len());
            headers.resize(width, String::new());
            let mut last_parent = String::new();
            for c_idx in 0..width {
                let top = headers[c_idx].trim().to_string();
                if !top.is_empty() && !top.starts_with("col_") {
                    last_parent = top.clone();
                }
                let sub = next_row.get(c_idx).map(|s| s.trim()).unwrap_or("");
                headers[c_idx] = if !sub.is_empty() && !last_parent.is_empty() && sub != last_parent
                {
                    format!("{last_parent} > {sub}")
                } else if !sub.is_empty() {
                    sub.to_string()
                } else if !headers[c_idx].is_empty() {
                    headers[c_idx].clone()
                } else {
                    format!("col_{}", c_idx + 1)
                };
            }
            body_start += 1;
        }
    }

    let width = headers.len().max(1);
    let mut data_rows = Vec::new();
    let mut total_rows = Vec::new();
    let mut plain_lines = vec![headers.join(" | ")];

    for row in raw_rows[body_start..].iter().take(2000) {
        if non_empty_count(row) == 0 {
            continue;
        }
        let mut normalized = Vec::with_capacity(width);
        for c in 0..width {
            normalized.push(row.get(c).map(|s| s.trim().to_string()).unwrap_or_default());
        }
        if plain_lines.len() < 120 {
            plain_lines.push(normalized.join(" | "));
        }
        if is_summary_row(&normalized) {
            total_rows.push(normalized);
        } else {
            data_rows.push(normalized);
        }
    }

    let plain_text = plain_lines.join("\n");
    let sensitivity_flags = scan_text_sensitive(&plain_text);

    let mut columns = Vec::with_capacity(headers.len());
    for (c_idx, h) in headers.iter().enumerate() {
        let mut samples = Vec::new();
        for r in data_rows.iter().take(10) {
            if let Some(val) = r.get(c_idx) {
                if !val.is_empty() {
                    let masked = if !scan_text_sensitive(val).is_empty() {
                        "[민감정보 마스킹]".to_string()
                    } else {
                        val.chars().take(60).collect()
                    };
                    samples.push(masked);
                    if samples.len() >= 3 {
                        break;
                    }
                }
            }
        }
        columns.push(ProfiledColumn {
            sheet_or_section: sheet_name.to_string(),
            col_ordinal: c_idx as i32,
            col_name: h.clone(),
            normalized_metric: normalize_column_metric(h).to_string(),
            data_type: infer_data_type(&samples).to_string(),
            unit_hint: detect_unit_hint(h, &samples).to_string(),
            sample_values: json!(samples),
        });
    }

    let mut combined_for_meta = format!("{sheet_name}\n{plain_text}");
    if combined_for_meta.len() > 64_000 {
        combined_for_meta.truncate(64_000);
    }
    let period_months = extract_period_months(&combined_for_meta);
    let topic_tags = classify_topics(&combined_for_meta);

    ProfiledTable {
        headers,
        data_rows,
        total_rows,
        columns,
        plain_text,
        period_months,
        topic_tags,
        sensitivity_flags,
    }
}

pub fn extract_looker_studio_urls(text: &str) -> Vec<String> {
    let mut out = BTreeSet::new();
    for prefix in [
        "https://lookerstudio.google.com/reporting/",
        "https://datastudio.google.com/reporting/",
    ] {
        let mut rest = text;
        while let Some(pos) = rest.find(prefix) {
            let after = &rest[pos + prefix.len()..];
            let id_len = after
                .bytes()
                .take_while(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
                .count();
            if id_len >= 8 {
                let id = &after[..id_len];
                out.insert(format!("https://lookerstudio.google.com/reporting/{id}"));
            }
            rest = &after[id_len..];
        }
    }
    out.into_iter().collect()
}

pub fn extract_google_workspace_urls(text: &str) -> Vec<(&'static str, String)> {
    let mut out = BTreeSet::new();
    let patterns = [
        ("google_sheets", "https://docs.google.com/spreadsheets/d/"),
        ("google_slides", "https://docs.google.com/presentation/d/"),
        ("google_docs", "https://docs.google.com/document/d/"),
    ];
    for (kind, prefix) in patterns {
        let mut rest = text;
        while let Some(pos) = rest.find(prefix) {
            let after = &rest[pos + prefix.len()..];
            let id_len = after
                .bytes()
                .take_while(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
                .count();
            if id_len >= 10 {
                out.insert((kind, after[..id_len].to_string()));
            }
            rest = &after[id_len..];
        }
    }
    out.into_iter().collect()
}

pub fn extract_bigquery_sql_sources(sql: &str, default_project: &str) -> Vec<String> {
    let mut out = BTreeSet::new();
    let tokens: Vec<&str> = sql
        .split(|c: char| c.is_whitespace() || matches!(c, '(' | ')' | ',' | ';'))
        .filter(|s| !s.is_empty())
        .collect();
    for i in 0..tokens.len() {
        let kw = tokens[i].to_ascii_uppercase();
        if (kw == "FROM" || kw == "JOIN") && i + 1 < tokens.len() {
            let raw = tokens[i + 1].trim_matches('`').trim();
            if raw.is_empty() || raw.starts_with('(') || raw.starts_with("UNNEST") {
                continue;
            }
            let dot_count = raw.matches('.').count();
            if dot_count == 2 {
                out.insert(raw.to_string());
            } else if dot_count == 1 && !default_project.is_empty() {
                out.insert(format!("{default_project}.{raw}"));
            }
        }
    }
    out.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_korean_and_iso_period_months() {
        let text = "2025-03 정산, '25.4 수정, 2025년 11월 기공료, 202601 마감, 26년 2월";
        let months = extract_period_months(text);
        assert_eq!(
            months,
            vec!["2025-03", "2025-04", "2025-11", "2026-01", "2026-02"]
        );
    }

    #[test]
    fn classifies_topics_and_profiles_merged_header_table() {
        let rows = vec![
            vec!["2025~2026년 외주기공료 집계표".to_string()],
            vec!["기준월".to_string(), "외주 기공료".to_string(), "".to_string()],
            vec!["".to_string(), "공급가(원)".to_string(), "건수".to_string()],
            vec!["2025-03".to_string(), "12,500,000".to_string(), "42".to_string()],
            vec!["합계".to_string(), "12,500,000".to_string(), "42".to_string()],
        ];
        let p = profile_2d_table("기공료_집계", &rows);
        assert_eq!(p.headers.len(), 3);
        assert_eq!(p.data_rows.len(), 1);
        assert_eq!(p.total_rows.len(), 1);
        assert!(p.topic_tags.contains(&"lab_fee".to_string()));
        assert!(p.period_months.contains(&"2025-03".to_string()));
        assert_eq!(p.columns[1].normalized_metric, "lab_fee");
        assert_eq!(p.columns[1].data_type, "number");
        assert_eq!(
            classify_topics("마케팅 광고비 및 DB 단가 정리").first().map(String::as_str),
            Some("marketing")
        );
    }

    #[test]
    fn extracts_looker_urls_and_bigquery_view_sources() {
        let text = "대시보드: https://lookerstudio.google.com/reporting/abc12345-def6/page/p_1 및 시트 https://docs.google.com/spreadsheets/d/1AbCdEfGhIjKlMnOpQrStUvWxYz/edit";
        assert_eq!(
            extract_looker_studio_urls(text),
            vec!["https://lookerstudio.google.com/reporting/abc12345-def6"]
        );
        assert_eq!(
            extract_google_workspace_urls(text),
            vec![("google_sheets", "1AbCdEfGhIjKlMnOpQrStUvWxYz".to_string())]
        );
        let sql = "SELECT * FROM `myproj.mart.lab_fee_monthly` a JOIN `staging.raw_lab` b ON a.id = b.id";
        assert_eq!(
            extract_bigquery_sql_sources(sql, "myproj"),
            vec![
                "myproj.mart.lab_fee_monthly".to_string(),
                "myproj.staging.raw_lab".to_string(),
            ]
        );
    }
}

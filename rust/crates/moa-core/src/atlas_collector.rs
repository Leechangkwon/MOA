#![forbid(unsafe_code)]

use std::collections::{BTreeMap, BTreeSet};
use std::io::{Cursor, Read};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::atlas_profiler::{classify_topics, extract_period_months, period_bounds, profile_2d_table};
use crate::sensitive::scan_text_sensitive;

pub const MAX_ZIP_FILES: usize = 500;
pub const MAX_ZIP_TOTAL_BYTES: usize = 50 * 1024 * 1024;
pub const MAX_SINGLE_DOC_BYTES: usize = 10 * 1024 * 1024;
const MAX_NESTED_ZIP_DEPTH: usize = 2;

pub const DEFAULT_SECURITY_KEYWORDS: &[&str] = &[
    "계정",
    "비밀번호",
    "패스워드",
    "password",
    "passwd",
    "secret",
    "api_key",
    "api key",
    "access_token",
    "private_key",
    "credential",
];

const DECISION_KEYWORDS: &[&str] = &[
    "확정",
    "결론",
    "승인",
    "진행",
    "합의",
    "결정",
    "공지",
    "마감",
    "TODO",
    "DECISION",
];

const MACRO_EXTS: &[&str] = &[".xlsm", ".docm", ".pptm", ".dotm", ".xltm", ".potm"];

const BINARY_SKIP_EXTS: &[&str] = &[
    ".png", ".jpg", ".jpeg", ".gif", ".webp", ".bmp", ".ico", ".svg", ".pdf", ".mp4", ".mov",
    ".mp3", ".wav", ".woff", ".woff2", ".ttf", ".otf", ".exe", ".dll", ".bin", ".ds_store",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ParsedUploadDoc {
    pub canonical_key: String,
    pub source_system: String,
    pub external_id: String,
    pub title: String,
    pub folder_trail: String,
    pub file_ext: String,
    pub doc_genre: String,
    pub body_text: String,
    pub content_sha256: String,
    pub table_headers: Vec<String>,
    pub table_rows: Vec<Vec<String>>,
    pub covered_months: Vec<String>,
    pub period_min: String,
    pub period_max: String,
    pub topic_tags: Vec<String>,
    pub meta_note: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UploadExtractReport {
    pub docs: Vec<ParsedUploadDoc>,
    pub skipped_binary_count: usize,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KakaoExportParsed {
    pub doc: ParsedUploadDoc,
    pub messages_parsed: usize,
    pub speakers_pseudonymized: usize,
    pub decisions_found: usize,
}

pub fn sha256_hex_bytes(data: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(data);
    hex::encode(h.finalize())
}

pub fn compute_content_sha256(text: &str) -> String {
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let trimmed = normalized.trim();
    sha256_hex_bytes(trimmed.as_bytes())
}

pub fn pseudonymize_speaker(speaker: &str, salt: &[u8]) -> String {
    let clean = speaker.trim();
    if clean.is_empty() {
        return "SPK_ANON".to_string();
    }
    let mut h = Sha256::new();
    h.update(salt);
    h.update(b":");
    h.update(clean.as_bytes());
    let digest = hex::encode(h.finalize());
    format!("SPK_{}", &digest[..8].to_ascii_uppercase())
}

/// Extracts a normalized 32-character lowercase hex Notion ID from raw UUID, dashed UUID, or Notion URL.
pub fn normalize_notion_id(raw: &str) -> Option<String> {
    let clean = raw.trim();
    if clean.is_empty() {
        return None;
    }
    // Check dashed UUID pattern 8-4-4-4-12 anywhere in string (prefer rightmost, like Notion URL slug)
    let bytes = clean.as_bytes();
    if bytes.len() >= 36 {
        for start in (0..=bytes.len() - 36).rev() {
            let slice = &bytes[start..start + 36];
            if slice[8] == b'-'
                && slice[13] == b'-'
                && slice[18] == b'-'
                && slice[23] == b'-'
            {
                let hex_part: String = slice
                    .iter()
                    .copied()
                    .filter(|&b| b != b'-')
                    .map(|b| (b as char).to_ascii_lowercase())
                    .collect();
                if hex_part.len() == 32 && hex_part.bytes().all(|b| b.is_ascii_hexdigit()) {
                    return Some(hex_part);
                }
            }
        }
    }
    // Check contiguous 32 hex chars (prefer rightmost)
    if bytes.len() >= 32 {
        for start in (0..=bytes.len() - 32).rev() {
            let slice = &bytes[start..start + 32];
            if slice.iter().all(|b| b.is_ascii_hexdigit()) {
                let prev_hex = start > 0 && bytes[start - 1].is_ascii_hexdigit();
                let next_hex = start + 32 < bytes.len() && bytes[start + 32].is_ascii_hexdigit();
                if !prev_hex && !next_hex {
                    return Some(
                        std::str::from_utf8(slice)
                            .unwrap_or("")
                            .to_ascii_lowercase(),
                    );
                }
            }
        }
    }
    None
}

/// Strips Notion's trailing 32-hex export suffix from filenames/folder names:
/// e.g. `"전략기획본부 1987d3035205806d9d8dde2a3fb73473"` -> `("전략기획본부", Some("1987d303..."))`.
pub fn strip_notion_export_suffix(stem: &str) -> (String, Option<String>) {
    let trimmed = stem.trim();
    if trimmed.len() > 33 {
        let split_at = trimmed.len() - 32;
        if trimmed.is_char_boundary(split_at) {
            let suffix = &trimmed[split_at..];
            let prefix = &trimmed[..split_at];
            if suffix.bytes().all(|b| b.is_ascii_hexdigit())
                && prefix
                    .chars()
                    .last()
                    .is_some_and(|c| c.is_whitespace() || c == '_')
            {
                let clean_title = prefix.trim_end_matches(|c: char| c.is_whitespace() || c == '_');
                if !clean_title.is_empty() {
                    return (clean_title.to_string(), Some(suffix.to_ascii_lowercase()));
                }
            }
        }
    }
    (trimmed.to_string(), None)
}

/// Checks title, path, and first 1500 chars of body against default + department security exclusion keywords.
pub fn is_security_excluded(
    title: &str,
    path_hint: &str,
    body_text: &str,
    dept_exclude_keywords: &[String],
) -> Option<String> {
    let title_low = title.to_ascii_lowercase();
    let path_low = path_hint.to_ascii_lowercase();
    let head_low: String = body_text
        .chars()
        .take(1500)
        .collect::<String>()
        .to_ascii_lowercase();

    for &kw in DEFAULT_SECURITY_KEYWORDS {
        let kw_low = kw.to_ascii_lowercase();
        if title_low.contains(&kw_low) || path_low.contains(&kw_low) {
            return Some(format!("title/path:{kw}"));
        }
    }
    for kw in dept_exclude_keywords {
        let clean = kw.trim();
        if clean.is_empty() {
            continue;
        }
        let kw_low = clean.to_ascii_lowercase();
        if title_low.contains(&kw_low) || path_low.contains(&kw_low) || head_low.contains(&kw_low) {
            return Some(format!("dept_exclude:{clean}"));
        }
    }
    None
}

fn validate_safe_archive_path(raw_name: &str) -> Result<String, String> {
    if raw_name.is_empty() || raw_name.contains('\0') {
        return Err("빈 아카이브 경로입니다".to_string());
    }
    let normalized = raw_name.replace('\\', "/");
    if normalized.starts_with('/') || normalized.starts_with("../") {
        return Err(format!("허용되지 않은 절대/상위 경로입니다: {raw_name}"));
    }
    let mut parts = Vec::new();
    for seg in normalized.split('/') {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." || seg.contains(':') {
            return Err(format!("경로 탈출 시도가 차단되었습니다: {raw_name}"));
        }
        parts.push(seg);
    }
    if parts.is_empty() {
        return Err("유효하지 않은 아카이브 경로입니다".to_string());
    }
    Ok(parts.join("/"))
}

fn file_ext_lower(path: &str) -> String {
    let base = path.rsplit('/').next().unwrap_or(path);
    match base.rfind('.') {
        Some(idx) if idx + 1 < base.len() => base[idx..].to_ascii_lowercase(),
        _ => String::new(),
    }
}

fn file_stem(path: &str) -> String {
    let base = path.rsplit('/').next().unwrap_or(path);
    match base.rfind('.') {
        Some(idx) if idx > 0 => base[..idx].to_string(),
        _ => base.to_string(),
    }
}

fn is_macro_filename(path: &str) -> bool {
    let low = path.to_ascii_lowercase();
    if low.ends_with("vbaproject.bin") {
        return true;
    }
    MACRO_EXTS.iter().any(|ext| low.ends_with(ext))
}

fn is_binary_skip_ext(path: &str) -> bool {
    let ext = file_ext_lower(path);
    let low = path.to_ascii_lowercase();
    low.starts_with("__macosx/")
        || low.contains("/__macosx/")
        || low.ends_with("/.ds_store")
        || BINARY_SKIP_EXTS.contains(&ext.as_str())
}

/// Simple RFC4180-compatible CSV parser for collected CSV files.
pub fn parse_csv_rows(text: &str) -> Vec<Vec<String>> {
    let clean = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut in_quotes = false;
    let mut chars = clean.chars().peekable();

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
                '"' if field.is_empty() => in_quotes = true,
                ',' => {
                    row.push(field.trim().to_string());
                    field.clear();
                }
                '\n' => {
                    row.push(field.trim().to_string());
                    field.clear();
                    if row.iter().any(|c| !c.is_empty()) {
                        rows.push(std::mem::take(&mut row));
                    } else {
                        row.clear();
                    }
                    if rows.len() >= 2000 {
                        break;
                    }
                }
                '\r' => {
                    if chars.peek() == Some(&'\n') {
                        chars.next();
                    }
                    row.push(field.trim().to_string());
                    field.clear();
                    if row.iter().any(|c| !c.is_empty()) {
                        rows.push(std::mem::take(&mut row));
                    } else {
                        row.clear();
                    }
                    if rows.len() >= 2000 {
                        break;
                    }
                }
                _ => field.push(ch),
            }
        }
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field.trim().to_string());
        if row.iter().any(|c| !c.is_empty()) {
            rows.push(row);
        }
    }
    rows
}

fn looks_like_kakao_export(text: &str) -> bool {
    let mut hits = 0usize;
    for line in text.lines().take(60) {
        let s = line.trim();
        if parse_kakao_pc_line(s).is_some() || parse_kakao_mobile_line(s).is_some() {
            hits += 1;
            if hits >= 2 {
                return true;
            }
        }
    }
    false
}

/// Parses KakaoTalk PC export line: `[Speaker] [오전 10:21] Message body`
fn parse_kakao_pc_line(line: &str) -> Option<(String, String)> {
    if !line.starts_with('[') {
        return None;
    }
    let end1 = line.find(']')?;
    let speaker = line[1..end1].trim();
    if speaker.is_empty() || speaker.len() > 80 {
        return None;
    }
    let rest1 = line[end1 + 1..].trim_start();
    if !rest1.starts_with('[') {
        return None;
    }
    let end2 = rest1.find(']')?;
    let time_part = rest1[1..end2].trim();
    if time_part.is_empty() || time_part.len() > 30 {
        return None;
    }
    let body = rest1[end2 + 1..].trim();
    Some((speaker.to_string(), body.to_string()))
}

/// Parses KakaoTalk Mobile export line: `2026. 12. 28. 오후 2:04, 원영덕 대리 : 내용`
fn parse_kakao_mobile_line(line: &str) -> Option<(String, String)> {
    let bytes = line.as_bytes();
    if bytes.len() < 12 || !bytes[0..4].iter().all(u8::is_ascii_digit) || bytes[4] != b'.' {
        return None;
    }
    let comma = line.find(',')?;
    let after_comma = line[comma + 1..].trim_start();
    let colon = after_comma.find(':')?;
    let speaker = after_comma[..colon].trim();
    if speaker.is_empty() || speaker.len() > 80 {
        return None;
    }
    let body = after_comma[colon + 1..].trim();
    Some((speaker.to_string(), body.to_string()))
}

/// Scrubs RRN/card digits from text snippets before storing external chat logs.
pub fn scrub_inline_phi(text: &str) -> String {
    if scan_text_sensitive(text).is_empty() {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0usize;
    while i < chars.len() {
        if chars[i].is_ascii_digit() {
            let start = i;
            let mut digit_count = 0usize;
            while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == '-') {
                if chars[i].is_ascii_digit() {
                    digit_count += 1;
                }
                i += 1;
            }
            let seg: String = chars[start..i].iter().collect();
            if digit_count >= 13 && !scan_text_sensitive(&seg).is_empty() {
                out.push_str("[민감정보 마스킹]");
            } else {
                out.push_str(&seg);
            }
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    out
}

/// Parses KakaoTalk `.txt` chat exports (PC & Mobile), pseudonymizes speakers, and extracts decisions.
pub fn parse_kakao_txt_export(
    filename: &str,
    raw_text: &str,
    dept_code: &str,
    salt: &[u8],
) -> KakaoExportParsed {
    let mut messages: Vec<(String, String)> = Vec::new();
    let mut decisions: Vec<String> = Vec::new();
    let mut speakers: BTreeSet<String> = BTreeSet::new();

    for line in raw_text.lines() {
        let s = line.trim();
        if s.is_empty() {
            continue;
        }
        let parsed = parse_kakao_pc_line(s).or_else(|| parse_kakao_mobile_line(s));
        let Some((speaker, body_raw)) = parsed else {
            continue;
        };
        let spk_tok = pseudonymize_speaker(&speaker, salt);
        let safe_body = scrub_inline_phi(&body_raw);
        speakers.insert(spk_tok.clone());
        if DECISION_KEYWORDS.iter().any(|kw| safe_body.contains(kw)) {
            decisions.push(format!("- {spk_tok}: {safe_body}"));
        }
        messages.push((spk_tok, safe_body));
    }

    let mut structured = Vec::new();
    structured.push(format!(
        "# 카카오톡 내보내기 — {} (메시지 {}건 · 가명화 참여자 {}명)",
        filename,
        messages.len(),
        speakers.len()
    ));
    structured.push(String::new());
    structured.push("## 주요 결정 · 확인 사항".to_string());
    if decisions.is_empty() {
        structured.push("- (주요 결정 키워드 없음)".to_string());
    } else {
        for d in decisions.iter().take(200) {
            structured.push(d.clone());
        }
    }
    structured.push(String::new());
    structured.push("## 대화 기록 (화자 가명화)".to_string());
    if messages.is_empty() {
        structured.push(scrub_inline_phi(raw_text.trim()));
    } else {
        for (spk, msg) in messages.iter().take(2000) {
            structured.push(format!("- {spk}: {msg}"));
        }
    }
    let body_text = structured.join("\n");
    let content_sha256 = compute_content_sha256(&body_text);
    let head_for_key = raw_text.chars().take(200).collect::<String>();
    let short_digest = &sha256_hex_bytes(format!("{filename}:{head_for_key}").as_bytes())[..12];
    let ext_id = format!("kakao_exp_{short_digest}");
    let covered_months = extract_period_months(&format!("{filename}\n{raw_text}"));
    let (period_min, period_max) = period_bounds(&covered_months);
    let topic_tags = classify_topics(&body_text);

    let doc = ParsedUploadDoc {
        canonical_key: format!("kakao_export:{dept_code}:{ext_id}"),
        source_system: "kakao_export".to_string(),
        external_id: ext_id,
        title: format!("카카오톡 대화 — {}", file_stem(filename)),
        folder_trail: format!("수집기 / 카카오톡 내보내기 / {dept_code}"),
        file_ext: "txt".to_string(),
        doc_genre: "meeting_log".to_string(),
        body_text,
        content_sha256,
        table_headers: Vec::new(),
        table_rows: Vec::new(),
        covered_months,
        period_min,
        period_max,
        topic_tags,
        meta_note: format!(
            "메시지 {}건 · 가명화 화자 {}명 · 결정 {}건",
            messages.len(),
            speakers.len(),
            decisions.len()
        ),
    };

    KakaoExportParsed {
        doc,
        messages_parsed: messages.len(),
        speakers_pseudonymized: speakers.len(),
        decisions_found: decisions.len(),
    }
}

fn flatten_telegram_text(val: &Value) -> String {
    match val {
        Value::String(s) => s.clone(),
        Value::Array(arr) => {
            let mut out = String::new();
            for item in arr {
                match item {
                    Value::String(s) => out.push_str(s),
                    Value::Object(map) => {
                        if let Some(t) = map.get("text").and_then(|v| v.as_str()) {
                            out.push_str(t);
                        }
                    }
                    _ => {}
                }
            }
            out
        }
        _ => String::new(),
    }
}

/// Parses Telegram Desktop Export `result.json` into zero-duplicate monthly department docs.
pub fn parse_telegram_export_json(
    filename: &str,
    raw_bytes: &[u8],
    _dept_code: &str,
    salt: &[u8],
) -> Result<Vec<ParsedUploadDoc>, String> {
    let parsed: Value = serde_json::from_slice(raw_bytes)
        .map_err(|_| "텔레그램 Export JSON 형식을 해석할 수 없습니다".to_string())?;

    let chats: Vec<&Value> = if let Some(list) = parsed
        .get("chats")
        .and_then(|c| c.get("list"))
        .and_then(|l| l.as_array())
    {
        list.iter().collect()
    } else if parsed.get("messages").and_then(|m| m.as_array()).is_some() {
        vec![&parsed]
    } else {
        return Err("텔레그램 messages 배열을 찾을 수 없습니다".to_string());
    };

    let mut docs = Vec::new();
    for chat in chats {
        let chat_name = chat
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("텔레그램 대화방")
            .trim()
            .to_string();
        let chat_id = chat
            .get("id")
            .map(|v| match v {
                Value::Number(n) => n.to_string(),
                Value::String(s) => s.clone(),
                _ => "0".to_string(),
            })
            .unwrap_or_else(|| "0".to_string());
        let Some(msgs) = chat.get("messages").and_then(|m| m.as_array()) else {
            continue;
        };

        let mut by_month: BTreeMap<String, Vec<(String, String, String)>> = BTreeMap::new();
        for m in msgs {
            if m.get("type").and_then(|v| v.as_str()) != Some("message") {
                continue;
            }
            let text_raw = m.get("text").map(flatten_telegram_text).unwrap_or_default();
            let text_clean = scrub_inline_phi(text_raw.trim());
            if text_clean.is_empty() {
                continue;
            }
            let date_str = m.get("date").and_then(|v| v.as_str()).unwrap_or("");
            let ym = if date_str.len() >= 7 {
                date_str[..7].to_string()
            } else {
                "unknown".to_string()
            };
            let from = m
                .get("from")
                .and_then(|v| v.as_str())
                .unwrap_or("member");
            let spk = pseudonymize_speaker(from, salt);
            by_month
                .entry(ym)
                .or_default()
                .push((date_str.to_string(), spk, text_clean));
        }

        for (ym, entries) in by_month {
            let mut lines = Vec::new();
            let mut decisions = Vec::new();
            lines.push(format!("# 텔레그램 아카이브 — {chat_name} ({ym})"));
            lines.push(format!("메시지 {}건 · 출처 {}", entries.len(), filename));
            lines.push(String::new());
            for (dt, spk, txt) in &entries {
                if DECISION_KEYWORDS.iter().any(|kw| txt.contains(kw)) {
                    decisions.push(format!("- [{dt}] {spk}: {txt}"));
                }
            }
            if !decisions.is_empty() {
                lines.push("## 주요 결정 · 공지".to_string());
                for d in decisions.iter().take(150) {
                    lines.push(d.clone());
                }
                lines.push(String::new());
            }
            lines.push("## 대화 기록 (화자 가명화)".to_string());
            for (dt, spk, txt) in entries.iter().take(1500) {
                lines.push(format!("- [{dt}] {spk}: {txt}"));
            }
            let body_text = lines.join("\n");
            let content_sha256 = compute_content_sha256(&body_text);
            let ext_id = format!("tg_{chat_id}_{ym}");
            let mut covered_months = extract_period_months(&format!("{ym}\n{body_text}"));
            if ym.len() == 7 && ym.as_bytes()[4] == b'-' && !covered_months.contains(&ym) {
                covered_months.push(ym.clone());
                covered_months.sort();
            }
            let (period_min, period_max) = period_bounds(&covered_months);
            let topic_tags = classify_topics(&body_text);
            docs.push(ParsedUploadDoc {
                canonical_key: format!("telegram_export:{chat_id}:{ym}"),
                source_system: "telegram_export".to_string(),
                external_id: ext_id,
                title: format!("텔레그램 — {chat_name} ({ym})"),
                folder_trail: format!("수집기 / 텔레그램 / {chat_name}"),
                file_ext: "json".to_string(),
                doc_genre: "meeting_log".to_string(),
                body_text,
                content_sha256,
                table_headers: Vec::new(),
                table_rows: Vec::new(),
                covered_months,
                period_min,
                period_max,
                topic_tags,
                meta_note: format!("메시지 {}건 · 결정 {}건", entries.len(), decisions.len()),
            });
        }
    }
    Ok(docs)
}

fn build_text_or_csv_doc(
    rel_path: &str,
    raw_bytes: &[u8],
    dept_code: &str,
    mode: &str,
    salt: &[u8],
) -> Result<Option<ParsedUploadDoc>, String> {
    if raw_bytes.len() > MAX_SINGLE_DOC_BYTES {
        return Err(format!("단일 파일이 10MB 제한을 초과했습니다: {rel_path}"));
    }
    let ext = file_ext_lower(rel_path);
    let raw_text = String::from_utf8_lossy(raw_bytes).into_owned();
    if raw_text.trim().is_empty() {
        return Ok(None);
    }

    if ext == ".json" && (mode == "telegram_json" || raw_text.contains("\"messages\"")) {
        let mut parsed = parse_telegram_export_json(rel_path, raw_bytes, dept_code, salt)?;
        return Ok(parsed.drain(..).next());
    }

    if ext == ".txt" && (mode == "kakao_txt" || looks_like_kakao_export(&raw_text)) {
        let k = parse_kakao_txt_export(rel_path, &raw_text, dept_code, salt);
        return Ok(Some(k.doc));
    }

    let stem = file_stem(rel_path);
    let (clean_title, notion_hex) = strip_notion_export_suffix(&stem);
    let trail_parts: Vec<String> = rel_path
        .split('/')
        .map(|seg| strip_notion_export_suffix(seg).0)
        .collect();
    let folder_trail = if trail_parts.len() > 1 {
        trail_parts[..trail_parts.len() - 1].join(" / ")
    } else {
        format!("수집기 / {dept_code}")
    };

    if ext == ".csv" {
        let rows_2d = parse_csv_rows(&raw_text);
        let profiled = profile_2d_table(&clean_title, &rows_2d);
        let content_sha256 = compute_content_sha256(&raw_text);
        let (canonical_key, source_system, external_id) = if let Some(ref nh) = notion_hex {
            (format!("notion_csv:{nh}"), "notion_export".to_string(), nh.clone())
        } else {
            let short = &sha256_hex_bytes(format!("{dept_code}:{rel_path}").as_bytes())[..16];
            (
                format!("upload_csv:{dept_code}:{short}"),
                "collector_upload".to_string(),
                format!("csv_{short}"),
            )
        };
        let (period_min, period_max) = period_bounds(&profiled.period_months);
        return Ok(Some(ParsedUploadDoc {
            canonical_key,
            source_system,
            external_id,
            title: clean_title,
            folder_trail,
            file_ext: "csv".to_string(),
            doc_genre: "ledger_table".to_string(),
            body_text: profiled.plain_text,
            content_sha256,
            table_headers: profiled.headers,
            table_rows: profiled.data_rows,
            covered_months: profiled.period_months,
            period_min,
            period_max,
            topic_tags: profiled.topic_tags,
            meta_note: format!("CSV {}행 프로파일링", rows_2d.len()),
        }));
    }

    // Markdown / plain text / Notion export page
    let content_sha256 = compute_content_sha256(&raw_text);
    let (canonical_key, source_system, external_id) = if let Some(ref nh) = notion_hex {
        (format!("notion:{nh}"), "notion_page".to_string(), nh.clone())
    } else {
        let short = &sha256_hex_bytes(format!("{dept_code}:{rel_path}").as_bytes())[..16];
        (
            format!("upload_doc:{dept_code}:{short}"),
            "collector_upload".to_string(),
            format!("doc_{short}"),
        )
    };
    let meta_str = format!("{clean_title}\n{folder_trail}\n{raw_text}");
    let covered_months = extract_period_months(&meta_str);
    let (period_min, period_max) = period_bounds(&covered_months);
    let topic_tags = classify_topics(&meta_str);
    let doc_genre = if topic_tags.iter().any(|t| t == "handover_sop") {
        "sop_guide"
    } else {
        "work_doc"
    };

    Ok(Some(ParsedUploadDoc {
        canonical_key,
        source_system,
        external_id,
        title: clean_title,
        folder_trail,
        file_ext: ext.trim_start_matches('.').to_string(),
        doc_genre: doc_genre.to_string(),
        body_text: raw_text,
        content_sha256,
        table_headers: Vec::new(),
        table_rows: Vec::new(),
        covered_months,
        period_min,
        period_max,
        topic_tags,
        meta_note: if notion_hex.is_some() {
            "노션 Export ID 식별".to_string()
        } else {
            "직접 업로드".to_string()
        },
    }))
}

fn extract_zip_recursive(
    bytes: &[u8],
    prefix: &str,
    dept_code: &str,
    mode: &str,
    salt: &[u8],
    depth: usize,
    total_files: &mut usize,
    total_bytes: &mut usize,
    report: &mut UploadExtractReport,
) -> Result<(), String> {
    if depth > MAX_NESTED_ZIP_DEPTH {
        return Err("중첩 ZIP 깊이가 최대 허용치(2단계)를 초과했습니다".to_string());
    }
    let reader = Cursor::new(bytes);
    let mut archive = zip::ZipArchive::new(reader)
        .map_err(|_| "유효한 ZIP 파일이 아닙니다".to_string())?;

    if archive.len() > MAX_ZIP_FILES {
        return Err(format!(
            "ZIP 내 항목 수가 허용 한도({MAX_ZIP_FILES}개)를 초과했습니다"
        ));
    }

    for idx in 0..archive.len() {
        let entry = archive
            .by_index(idx)
            .map_err(|_| "ZIP 항목을 읽을 수 없습니다".to_string())?;
        if entry.is_dir() {
            continue;
        }
        // Block symlinks inside ZIP (POSIX mode 0o120000)
        if let Some(unix_mode) = entry.unix_mode() {
            if (unix_mode & 0o170000) == 0o120000 {
                return Err(format!("ZIP 내 심볼릭 링크가 차단되었습니다: {}", entry.name()));
            }
        }
        let safe_rel = validate_safe_archive_path(entry.name())?;
        let full_rel = if prefix.is_empty() {
            safe_rel.clone()
        } else {
            format!("{prefix}/{safe_rel}")
        };
        if is_macro_filename(&full_rel) {
            return Err(format!("매크로 포함 파일은 허용되지 않습니다: {full_rel}"));
        }
        if is_binary_skip_ext(&full_rel) {
            report.skipped_binary_count += 1;
            continue;
        }

        *total_files += 1;
        if *total_files > MAX_ZIP_FILES {
            return Err(format!(
                "총 처리 파일 수가 허용 한도({MAX_ZIP_FILES}개)를 초과했습니다"
            ));
        }

        let ext = file_ext_lower(&full_rel);
        if !matches!(ext.as_str(), ".zip" | ".md" | ".markdown" | ".txt" | ".csv" | ".json") {
            report.skipped_binary_count += 1;
            continue;
        }

        let declared = entry.size() as usize;
        if declared > MAX_ZIP_TOTAL_BYTES || *total_bytes + declared > MAX_ZIP_TOTAL_BYTES {
            return Err("ZIP 압축 해제 용량이 허용 한도(50MB)를 초과했습니다".to_string());
        }

        let mut buf = Vec::with_capacity(declared.min(1024 * 1024));
        let mut limited = entry.take((MAX_ZIP_TOTAL_BYTES - *total_bytes + 1) as u64);
        limited
            .read_to_end(&mut buf)
            .map_err(|_| format!("ZIP 항목 읽기 실패: {full_rel}"))?;
        *total_bytes += buf.len();
        if *total_bytes > MAX_ZIP_TOTAL_BYTES {
            return Err("ZIP 압축 해제 용량이 허용 한도(50MB)를 초과했습니다".to_string());
        }

        if ext == ".zip" {
            let nested_prefix = file_stem(&full_rel);
            extract_zip_recursive(
                &buf,
                &nested_prefix,
                dept_code,
                mode,
                salt,
                depth + 1,
                total_files,
                total_bytes,
                report,
            )?;
            continue;
        }

        if ext == ".json" && (mode == "telegram_json" || full_rel.ends_with("result.json")) {
            match parse_telegram_export_json(&full_rel, &buf, dept_code, salt) {
                Ok(mut tg_docs) => report.docs.append(&mut tg_docs),
                Err(e) => report.warnings.push(format!("{full_rel}: {e}")),
            }
            continue;
        }

        match build_text_or_csv_doc(&full_rel, &buf, dept_code, mode, salt) {
            Ok(Some(doc)) => report.docs.push(doc),
            Ok(None) => {}
            Err(e) => report.warnings.push(e),
        }
    }
    Ok(())
}

/// Safe entry point for uploading `.zip`, `.md`, `.txt`, `.csv`, `.json` into the zero-duplicate collector.
pub fn extract_documents_from_upload(
    filename: &str,
    bytes: &[u8],
    dept_code: &str,
    mode: &str,
    salt: &[u8],
) -> Result<UploadExtractReport, String> {
    let safe_name = validate_safe_archive_path(filename)?;
    if is_macro_filename(&safe_name) {
        return Err(format!("매크로 포함 파일은 허용되지 않습니다: {safe_name}"));
    }
    if bytes.len() > MAX_ZIP_TOTAL_BYTES {
        return Err("업로드 파일 크기가 50MB 제한을 초과했습니다".to_string());
    }

    let ext = file_ext_lower(&safe_name);
    let mut report = UploadExtractReport {
        docs: Vec::new(),
        skipped_binary_count: 0,
        warnings: Vec::new(),
    };

    if ext == ".zip" {
        let mut total_files = 0usize;
        let mut total_bytes = 0usize;
        extract_zip_recursive(
            bytes,
            "",
            dept_code,
            mode,
            salt,
            0,
            &mut total_files,
            &mut total_bytes,
            &mut report,
        )?;
        return Ok(report);
    }

    if ext == ".json" {
        let mut tg_docs = parse_telegram_export_json(&safe_name, bytes, dept_code, salt)?;
        report.docs.append(&mut tg_docs);
        return Ok(report);
    }

    if !matches!(ext.as_str(), ".md" | ".markdown" | ".txt" | ".csv") {
        return Err(format!(
            "지원되지 않는 확장자입니다 ({ext}). .zip, .md, .txt, .csv, .json 파일만 수집할 수 있습니다."
        ));
    }

    if let Some(doc) = build_text_or_csv_doc(&safe_name, bytes, dept_code, mode, salt)? {
        report.docs.push(doc);
    }
    Ok(report)
}

/// Helper to build a single manual pasted document for the zero-duplicate collector.
pub fn build_manual_collector_doc(
    dept_code: &str,
    title: &str,
    content: &str,
    source_hint: &str,
    external_id_opt: Option<&str>,
) -> ParsedUploadDoc {
    let clean_title = title.trim().to_string();
    let clean_body = content.trim().to_string();
    let content_sha256 = compute_content_sha256(&clean_body);
    let notion_norm = external_id_opt.and_then(normalize_notion_id);
    let (canonical_key, source_system, external_id) = if let Some(nh) = notion_norm {
        (format!("notion:{nh}"), "notion_page".to_string(), nh)
    } else if let Some(ext) = external_id_opt.map(str::trim).filter(|s| !s.is_empty()) {
        (
            format!("manual:{dept_code}:{ext}"),
            "collector_manual".to_string(),
            ext.to_string(),
        )
    } else {
        let short = &sha256_hex_bytes(format!("{dept_code}:{clean_title}").as_bytes())[..16];
        (
            format!("manual:{dept_code}:{short}"),
            "collector_manual".to_string(),
            format!("manual_{short}"),
        )
    };
    let meta = format!("{clean_title}\n{source_hint}\n{clean_body}");
    let covered_months = extract_period_months(&meta);
    let (period_min, period_max) = period_bounds(&covered_months);
    let topic_tags = classify_topics(&meta);
    let trail = if source_hint.trim().is_empty() {
        format!("수집기 / 직접 입력 / {dept_code}")
    } else {
        format!("수집기 / {}", source_hint.trim())
    };
    ParsedUploadDoc {
        canonical_key,
        source_system,
        external_id,
        title: clean_title,
        folder_trail: trail,
        file_ext: "md".to_string(),
        doc_genre: "work_doc".to_string(),
        body_text: clean_body,
        content_sha256,
        table_headers: Vec::new(),
        table_rows: Vec::new(),
        covered_months,
        period_min,
        period_max,
        topic_tags,
        meta_note: "직접 입력 수집".to_string(),
    }
}

pub fn build_table_json_values(
    headers: &[String],
    rows: &[Vec<String>],
) -> (Value, Value) {
    (json!(headers), json!(rows))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn normalizes_notion_ids_and_export_suffixes() {
        assert_eq!(
            normalize_notion_id(
                "https://www.notion.so/TU-1b57d303520580d69adbf557fcceae51?pvs=4"
            )
            .as_deref(),
            Some("1b57d303520580d69adbf557fcceae51")
        );
        assert_eq!(
            normalize_notion_id("1987d303-5205-806d-9d8d-de2a3fb73473").as_deref(),
            Some("1987d3035205806d9d8dde2a3fb73473")
        );
        let (title, hex_id) =
            strip_notion_export_suffix("전략기획본부 1987d3035205806d9d8dde2a3fb73473");
        assert_eq!(title, "전략기획본부");
        assert_eq!(hex_id.as_deref(), Some("1987d3035205806d9d8dde2a3fb73473"));
    }

    #[test]
    fn enforces_security_keyword_exclusion() {
        assert!(is_security_excluded(
            "사내 TU 계정 목록",
            "common_hq/accounts.md",
            "body",
            &["TU 계정".to_string()]
        )
        .is_some());
        assert!(is_security_excluded(
            "API_KEY 저장소",
            "dev/key.md",
            "body",
            &[]
        )
        .is_some());
        assert!(is_security_excluded(
            "2026년 1월 기공료 정산",
            "finance/lab_fee.md",
            "2026-01 기공료 150,000,000원 확정",
            &["TU 계정".to_string()]
        )
        .is_none());
    }

    #[test]
    fn parses_kakao_pc_and_mobile_exports_with_pseudonymization() {
        let sample = "\
[서재원 대표] [오후 2:04] 2026년 12월 기공료 정산 확정 진행합니다.
2026. 12. 28. 오후 2:11, 박석민 대표 : 네 승인 완료했습니다.
";
        let res = parse_kakao_txt_export("제티_AI_POC.txt", sample, "strategy", b"test-salt");
        assert_eq!(res.messages_parsed, 2);
        assert_eq!(res.speakers_pseudonymized, 2);
        assert_eq!(res.decisions_found, 2);
        assert!(!res.doc.body_text.contains("서재원 대표"));
        assert!(!res.doc.body_text.contains("박석민 대표"));
        assert!(res.doc.body_text.contains("SPK_"));
        assert!(res.doc.covered_months.contains(&"2026-12".to_string()));
    }

    #[test]
    fn rejects_zip_slip_and_macro_files_and_extracts_nested_notion_zip() {
        // 1. Zip-slip
        let mut slip_buf = Vec::new();
        {
            let mut zw = zip::ZipWriter::new(Cursor::new(&mut slip_buf));
            let opts = zip::write::SimpleFileOptions::default();
            zw.start_file("../evil.md", opts).unwrap();
            zw.write_all(b"evil").unwrap();
            zw.finish().unwrap();
        }
        assert!(
            extract_documents_from_upload("slip.zip", &slip_buf, "strategy", "auto", b"s").is_err()
        );

        // 2. Macro file
        let mut macro_buf = Vec::new();
        {
            let mut zw = zip::ZipWriter::new(Cursor::new(&mut macro_buf));
            let opts = zip::write::SimpleFileOptions::default();
            zw.start_file("sheet/report.xlsm", opts).unwrap();
            zw.write_all(b"macro").unwrap();
            zw.finish().unwrap();
        }
        assert!(
            extract_documents_from_upload("m.zip", &macro_buf, "strategy", "auto", b"s").is_err()
        );

        // 3. Nested Notion ZIP
        let mut inner_zip = Vec::new();
        {
            let mut zw = zip::ZipWriter::new(Cursor::new(&mut inner_zip));
            let opts = zip::write::SimpleFileOptions::default();
            zw.start_file(
                "Export/전략회의 1987d3035205806d9d8dde2a3fb73473.md",
                opts,
            )
            .unwrap();
            zw.write_all("2026년 11월 기공료 점검 회의록".as_bytes())
                .unwrap();
            zw.finish().unwrap();
        }
        let mut outer_zip = Vec::new();
        {
            let mut zw = zip::ZipWriter::new(Cursor::new(&mut outer_zip));
            let opts = zip::write::SimpleFileOptions::default();
            zw.start_file("Export-1234.zip", opts).unwrap();
            zw.write_all(&inner_zip).unwrap();
            zw.finish().unwrap();
        }
        let rep =
            extract_documents_from_upload("notion_export.zip", &outer_zip, "strategy", "auto", b"s")
                .unwrap();
        assert_eq!(rep.docs.len(), 1);
        assert_eq!(rep.docs[0].canonical_key, "notion:1987d3035205806d9d8dde2a3fb73473");
        assert_eq!(rep.docs[0].title, "전략회의");
    }

    #[test]
    fn parses_telegram_desktop_export_json() {
        let sample = json!({
            "name": "전략기획방",
            "id": 998877,
            "messages": [
                {"id": 1, "type": "message", "date": "2026-12-20T10:00:00", "from": "이과장", "text": "2026년 12월 기공료 보고 확정"},
                {"id": 2, "type": "message", "date": "2026-12-21T11:00:00", "from": "최팀장", "text": [{"type": "plain", "text": "진행 "}, {"type": "link", "text": "https://tugether.ai"}]}
            ]
        });
        let docs = parse_telegram_export_json(
            "result.json",
            serde_json::to_vec(&sample).unwrap().as_slice(),
            "strategy",
            b"salt",
        )
        .unwrap();
        assert_eq!(docs.len(), 1);
        assert_eq!(docs[0].canonical_key, "telegram_export:998877:2026-12");
        assert!(docs[0].body_text.contains("SPK_"));
        assert!(!docs[0].body_text.contains("이과장"));
    }
}

use std::collections::HashMap;
use std::fs::File;
use std::io::Read;
use std::path::Path;

use crate::upload::preview_kind_for_ext;

pub const SENSITIVE_KEYWORDS: &[&str] = &["급여", "연봉", "주민번호", "계좌번호", "여권번호"];
const RRN_WEIGHTS: [u32; 12] = [2, 3, 4, 5, 6, 7, 8, 9, 2, 3, 4, 5];
const MAX_TEXT_READ: usize = 1024 * 1024;
const MAX_OFFICE_ENTRY_READ: usize = 8 * 1024 * 1024;
const MAX_EXCERPT_BYTES: usize = 65_536;

/// Scans a temporary uploaded/fetched file for RRN, credit card numbers, and sensitive keywords.
/// Returns only non-zero category counts (never matched values).
pub fn scan_file_sensitive(path: &Path, ext: &str) -> HashMap<&'static str, usize> {
    let text = extract_text_bounded(path, ext);
    if text.is_empty() {
        return HashMap::new();
    }
    scan_text_sensitive(&text)
}

pub fn scan_text_sensitive(text: &str) -> HashMap<&'static str, usize> {
    let mut out = HashMap::new();
    let rrn = count_rrn(text);
    if rrn > 0 {
        out.insert("rrn", rrn);
    }
    let card = count_card(text);
    if card > 0 {
        out.insert("card", card);
    }
    let kw = count_keywords(text);
    if kw > 0 {
        out.insert("keyword", kw);
    }
    out
}

fn extract_text_bounded(path: &Path, ext: &str) -> String {
    let kind = preview_kind_for_ext(ext);
    if !matches!(kind, "text" | "table" | "office") {
        return String::new();
    }
    if matches!(kind, "text" | "table") {
        let Ok(mut f) = File::open(path) else {
            return String::new();
        };
        let mut buf = vec![0u8; MAX_TEXT_READ];
        let Ok(n) = f.read(&mut buf) else {
            return String::new();
        };
        buf.truncate(n);
        let text = String::from_utf8_lossy(&buf);
        if kind == "table" {
            return text.lines().take(200).collect::<Vec<_>>().join("\n");
        }
        return text.chars().take(20_000).collect();
    }

    // office: extract XML text from docx/pptx/xlsx/hwpx inside zip container cleanly
    let Ok(f) = File::open(path) else {
        return String::new();
    };
    let Ok(mut archive) = zip::ZipArchive::new(f) else {
        return String::new();
    };
    let ext_low = ext.to_ascii_lowercase();
    let mut collected = String::new();
    for idx in 0..archive.len().min(200) {
        let Ok(entry) = archive.by_index(idx) else {
            continue;
        };
        let name = entry.name().to_ascii_lowercase();
        let wanted = match ext_low.as_str() {
            "docx" => name.starts_with("word/") && name.ends_with(".xml"),
            "pptx" => name.starts_with("ppt/slides/") && name.ends_with(".xml"),
            "xlsx" => {
                (name == "xl/sharedstrings.xml" || name.starts_with("xl/worksheets/"))
                    && name.ends_with(".xml")
            }
            "hwpx" => name.starts_with("contents/section") && name.ends_with(".xml"),
            _ => false,
        };
        if !wanted || entry.size() > MAX_OFFICE_ENTRY_READ as u64 {
            continue;
        }
        let mut xml = String::new();
        if entry.take(MAX_OFFICE_ENTRY_READ as u64).read_to_string(&mut xml).is_ok() {
            strip_xml_tags(&xml, &mut collected);
            collected.push('\n');
            if collected.len() >= MAX_EXCERPT_BYTES {
                break;
            }
        }
    }
    collected
}

fn strip_xml_tags(xml: &str, out: &mut String) {
    let mut in_tag = false;
    let mut last_space = true;
    for ch in xml.chars() {
        match ch {
            '<' => {
                in_tag = true;
                if !last_space {
                    out.push(' ');
                    last_space = true;
                }
            }
            '>' => in_tag = false,
            _ if !in_tag => {
                out.push(ch);
                last_space = ch.is_whitespace();
                if out.len() >= MAX_EXCERPT_BYTES {
                    return;
                }
            }
            _ => {}
        }
    }
}

fn count_rrn(text: &str) -> usize {
    let bytes = text.as_bytes();
    let mut hits = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        if !bytes[i].is_ascii_digit() {
            i += 1;
            continue;
        }
        let prev_word = i > 0 && (bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_');
        if prev_word {
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
            continue;
        }
        // Match \b\d{6}-?\d{7}\b
        if i + 13 <= bytes.len()
            && bytes[i..i + 6].iter().all(u8::is_ascii_digit)
        {
            let (digits_slice, after) = if bytes[i + 6] == b'-' {
                if i + 14 <= bytes.len() && bytes[i + 7..i + 14].iter().all(u8::is_ascii_digit) {
                    let mut d = [0u8; 13];
                    d[..6].copy_from_slice(&bytes[i..i + 6]);
                    d[6..13].copy_from_slice(&bytes[i + 7..i + 14]);
                    (Some(d), i + 14)
                } else {
                    (None, i + 1)
                }
            } else if bytes[i + 6..i + 13].iter().all(u8::is_ascii_digit) {
                let mut d = [0u8; 13];
                d.copy_from_slice(&bytes[i..i + 13]);
                (Some(d), i + 13)
            } else {
                (None, i + 1)
            };

            if let Some(d) = digits_slice {
                let next_word = after < bytes.len()
                    && (bytes[after].is_ascii_alphanumeric() || bytes[after] == b'_');
                if !next_word {
                    let gender = d[6] - b'0';
                    if (1..=4).contains(&gender) && rrn_check_digit(&d) {
                        hits += 1;
                    }
                    i = after;
                    continue;
                }
            }
        }
        i += 1;
    }
    hits
}

fn rrn_check_digit(d: &[u8; 13]) -> bool {
    let mut sum = 0u32;
    for (idx, w) in RRN_WEIGHTS.iter().enumerate() {
        sum += ((d[idx] - b'0') as u32) * w;
    }
    let expected = (11 - (sum % 11)) % 10;
    expected == (d[12] - b'0') as u32
}

fn count_card(text: &str) -> usize {
    let bytes = text.as_bytes();
    let mut hits = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        if !bytes[i].is_ascii_digit() {
            i += 1;
            continue;
        }
        let prev_word = i > 0 && (bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_');
        if prev_word {
            i += 1;
            continue;
        }
        let mut digits = Vec::with_capacity(20);
        let mut j = i;
        while j < bytes.len() && digits.len() <= 20 {
            if bytes[j].is_ascii_digit() {
                digits.push(bytes[j] - b'0');
                j += 1;
            } else if matches!(bytes[j], b' ' | b'-')
                && j + 1 < bytes.len()
                && bytes[j + 1].is_ascii_digit()
            {
                j += 1;
            } else {
                break;
            }
        }
        let next_word =
            j < bytes.len() && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'_');
        if !next_word && (13..=19).contains(&digits.len()) && luhn(&digits) {
            hits += 1;
        }
        i = j.max(i + 1);
    }
    hits
}

fn luhn(digits: &[u8]) -> bool {
    let mut sum = 0u32;
    let mut double = false;
    for &n in digits.iter().rev() {
        let mut v = n as u32;
        if double {
            v *= 2;
            if v > 9 {
                v -= 9;
            }
        }
        sum += v;
        double = !double;
    }
    sum % 10 == 0
}

fn count_keywords(text: &str) -> usize {
    SENSITIVE_KEYWORDS
        .iter()
        .map(|kw| text.matches(kw).count())
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_keywords_and_luhn_without_false_positives() {
        let m = scan_text_sensitive("이번 달 급여 명세서 및 900101-1234561 테스트");
        assert_eq!(m.get("keyword"), Some(&1));
        let clean = scan_text_sensitive("일반 보고서 1234567890123456 숫자");
        assert!(!clean.contains_key("rrn"));
    }
}

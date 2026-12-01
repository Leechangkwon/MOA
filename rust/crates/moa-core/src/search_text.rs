use std::collections::HashSet;

pub const MAX_TOKENS: usize = 20_000;

pub const SEARCH_SHORT_MSG: &str = "공백을 제외하고 두 글자 이상 입력해 주세요.";
pub const SEARCH_TIMEOUT_MSG: &str = "결과가 너무 많거나 오래 걸립니다 — 검색어를 더 구체적으로 입력해 주세요.";
pub const SEARCH_BUSY_MSG: &str = "앞선 검색을 마치는 중입니다. 잠시 뒤 다시 시도해 주세요.";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueryTerm {
    pub text: String,
    pub tokens: Vec<String>,
    pub recheck: bool,
    pub hangul: bool,
}

fn is_hangul_syllable(ch: char) -> bool {
    ('\u{AC00}'..='\u{D7A3}').contains(&ch)
}

fn is_jamo_l(ch: char) -> bool {
    ('\u{1100}'..='\u{1112}').contains(&ch)
}

fn is_jamo_v(ch: char) -> bool {
    ('\u{1161}'..='\u{1175}').contains(&ch)
}

fn is_jamo_t(ch: char) -> bool {
    ('\u{11A8}'..='\u{11C2}').contains(&ch)
}

/// Composes Hangul NFD Jamo (`L + V [+ T]` and `LV + T`) into NFC syllables (`U+AC00..=D7A3`).
pub fn compose(input: &str) -> String {
    if !input
        .chars()
        .any(|c| ('\u{1100}'..='\u{11FF}').contains(&c))
    {
        return input.to_string();
    }

    let chars: Vec<char> = input.chars().collect();
    let mut pass1 = String::with_capacity(input.len());
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if is_jamo_l(c) && i + 1 < chars.len() && is_jamo_v(chars[i + 1]) {
            let l = (c as u32) - 0x1100;
            let v = (chars[i + 1] as u32) - 0x1161;
            let mut t = 0u32;
            let mut adv = 2;
            if i + 2 < chars.len() && is_jamo_t(chars[i + 2]) {
                t = (chars[i + 2] as u32) - 0x11A7;
                adv = 3;
            }
            if let Some(syl) = char::from_u32(0xAC00 + (l * 21 + v) * 28 + t) {
                pass1.push(syl);
                i += adv;
                continue;
            }
        }
        pass1.push(c);
        i += 1;
    }

    let chars2: Vec<char> = pass1.chars().collect();
    let mut out = String::with_capacity(pass1.len());
    let mut j = 0;
    while j < chars2.len() {
        let c = chars2[j];
        if is_hangul_syllable(c) && j + 1 < chars2.len() && is_jamo_t(chars2[j + 1]) {
            let syl = (c as u32) - 0xAC00;
            if syl % 28 == 0 {
                let t = (chars2[j + 1] as u32) - 0x11A7;
                if let Some(combined) = char::from_u32(0xAC00 + syl + t) {
                    out.push(combined);
                    j += 2;
                    continue;
                }
            }
        }
        out.push(c);
        j += 1;
    }
    out
}

/// Extracts deduplicated Hangul unigram + bigram tokens matching `SearchText::indexTokens`.
pub fn index_tokens(parts: &[&str], do_compose: bool) -> (Vec<String>, bool) {
    let mut seen: HashSet<String> = HashSet::new();
    let mut tokens: Vec<String> = Vec::new();
    let mut truncated = false;

    'outer: for &part in parts {
        if part.is_empty() {
            continue;
        }
        let owned;
        let text = if do_compose {
            owned = compose(part);
            owned.as_str()
        } else {
            part
        };

        let mut run: Vec<char> = Vec::new();
        for ch in text.chars().chain(std::iter::once('\0')) {
            if is_hangul_syllable(ch) {
                run.push(ch);
                continue;
            }
            if !run.is_empty() {
                for idx in 0..run.len() {
                    let uni: String = std::iter::once(run[idx]).collect();
                    if seen.insert(uni.clone()) {
                        if tokens.len() >= MAX_TOKENS {
                            truncated = true;
                            break 'outer;
                        }
                        tokens.push(uni);
                    }
                    if idx + 1 < run.len() {
                        let mut bi = String::with_capacity(6);
                        bi.push(run[idx]);
                        bi.push(run[idx + 1]);
                        if seen.insert(bi.clone()) {
                            if tokens.len() >= MAX_TOKENS {
                                truncated = true;
                                break 'outer;
                            }
                            tokens.push(bi);
                        }
                    }
                }
                run.clear();
            }
        }
    }

    (tokens, truncated)
}

pub fn index_text(parts: &[&str]) -> (String, bool) {
    let (toks, truncated) = index_tokens(parts, true);
    (toks.join(" "), truncated)
}

pub fn index_text_file(parts: &[&str]) -> (String, bool) {
    let (a, ta) = index_tokens(parts, true);
    let (b, tb) = index_tokens(parts, false);
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    let mut truncated = ta || tb;

    for tok in a.into_iter().chain(b.into_iter()) {
        if seen.insert(tok.clone()) {
            if out.len() >= MAX_TOKENS {
                truncated = true;
                break;
            }
            out.push(tok);
        }
    }
    (out.join(" "), truncated)
}

pub fn query_terms(q: &str) -> Vec<QueryTerm> {
    let composed = compose(q);
    let mut seen = HashSet::new();
    let mut out = Vec::new();

    for raw in composed.split_whitespace() {
        if raw.is_empty() || !seen.insert(raw.to_string()) {
            continue;
        }
        let term = raw.to_string();
        let chars: Vec<char> = term.chars().collect();
        let pure_hangul = !chars.is_empty() && chars.iter().all(|&c| is_hangul_syllable(c));
        let mut tokens: Vec<String> = Vec::new();
        let mut tok_seen: HashSet<String> = HashSet::new();

        let mut run: Vec<char> = Vec::new();
        for ch in term.chars().chain(std::iter::once('\0')) {
            if is_hangul_syllable(ch) {
                run.push(ch);
                continue;
            }
            if !run.is_empty() {
                if run.len() == 1 {
                    let s: String = std::iter::once(run[0]).collect();
                    if tok_seen.insert(s.clone()) {
                        tokens.push(s);
                    }
                } else {
                    for idx in 0..run.len() - 1 {
                        let mut bi = String::with_capacity(6);
                        bi.push(run[idx]);
                        bi.push(run[idx + 1]);
                        if tok_seen.insert(bi.clone()) {
                            tokens.push(bi);
                        }
                    }
                }
                run.clear();
            }
        }

        out.push(QueryTerm {
            text: term,
            tokens,
            recheck: !(pure_hangul && chars.len() <= 2),
            hangul: pure_hangul,
        });
    }

    out
}

pub fn tsquery(terms: &[QueryTerm]) -> Option<String> {
    let mut seen = HashSet::new();
    let mut all = Vec::new();
    for term in terms {
        for tok in &term.tokens {
            let cnt = tok.chars().count();
            if (1..=2).contains(&cnt) && tok.chars().all(is_hangul_syllable) && seen.insert(tok.clone()) {
                all.push(tok.clone());
            }
        }
    }
    if all.is_empty() {
        None
    } else {
        Some(all.join(" & "))
    }
}

pub fn has_word_char(q: &str) -> bool {
    q.chars().any(|c| c.is_alphanumeric())
}

pub fn like_pattern(term: &str) -> String {
    let mut out = String::with_capacity(term.len() + 4);
    out.push('%');
    for ch in term.chars() {
        if matches!(ch, '#' | '%' | '_') {
            out.push('#');
        }
        out.push(ch);
    }
    out.push('%');
    out
}

pub fn long_enough(q: &str) -> bool {
    let composed = compose(q);
    composed.chars().filter(|c| !c.is_whitespace()).count() >= 2
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn composes_nfd_and_lv_plus_t() {
        assert_eq!(compose("\u{1112}\u{1172}\u{1100}\u{1161}"), "휴가");
        assert_eq!(compose("가\u{11A8}"), "각");
        assert_eq!(compose("ABC"), "ABC");
    }

    #[test]
    fn hangul_bigram_indexing_and_tsquery_match_php() {
        let (txt, trunc) = index_text(&["휴가를 갑니다"]);
        assert!(!trunc);
        let toks: Vec<&str> = txt.split(' ').collect();
        for needed in ["휴", "휴가", "가", "가를", "를", "갑", "갑니", "니", "니다", "다"] {
            assert!(toks.contains(&needed), "missing token {needed}");
        }

        let terms = query_terms("휴가");
        assert_eq!(terms.len(), 1);
        assert!(terms[0].hangul);
        assert!(!terms[0].recheck);
        assert_eq!(tsquery(&terms).as_deref(), Some("휴가"));

        let terms3 = query_terms("휴가를 report");
        assert_eq!(terms3.len(), 2);
        assert!(terms3[0].recheck);
        assert!(!terms3[1].hangul);
        assert_eq!(tsquery(&terms3).as_deref(), Some("휴가 & 가를"));
    }

    #[test]
    fn length_and_like_escape() {
        assert!(!long_enough(" a "));
        assert!(long_enough("가 나"));
        assert_eq!(like_pattern("50%_#test"), "%50#%#_##test%");
    }
}

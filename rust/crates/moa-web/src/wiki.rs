use std::fmt::Write as _;
use std::path::Path;

use serde::Deserialize;

use crate::html::escape_html;

pub const BOOKS: &[(&str, &str, &str, &str, &str, &str)] = &[
    (
        "qaredi",
        "Qaredi",
        "사이트 전체 — 이름·런처·폴더 구조, 두 앱의 관계와 통합 기록",
        "사이트가 무엇이고 어떻게 나뉘어 있는지부터 봅니다.",
        "기획(Q-0)과 통합(Q-1)을 차례로 적었습니다.",
        "Q",
    ),
    (
        "tbox",
        "t-box",
        "사내 파일 공유 — 단계마다 무엇을 만들고 무엇을 막았나",
        "이 서비스가 무엇이고 어떤 말을 쓰는지부터 봅니다.",
        "1단계부터 차례로 무엇을 만들고 무엇을 막았는지 적었습니다.",
        "T",
    ),
    (
        "community",
        "커뮤니티",
        "개인 업무 공간 — 블록 문서·공개 범위·이력·상태",
        "커뮤니티가 무엇이고 누가 무엇을 볼 수 있는지부터 봅니다.",
        "3단계부터 차례로 무엇을 만들고 무엇을 막았는지 적었습니다.",
        "C",
    ),
];

pub const LEGACY_BOOK: &str = "tbox";

#[derive(Debug, Clone, Deserialize)]
pub struct WikiIndex {
    #[serde(default)]
    pub guide: Vec<WikiIndexEntry>,
    #[serde(default)]
    pub stage: Vec<WikiIndexEntry>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct WikiIndexEntry {
    pub slug: String,
    pub title: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub stage: Option<serde_json::Value>,
    #[serde(default)]
    pub updated: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct WikiArticle {
    pub slug: String,
    pub title: String,
    #[serde(default)]
    pub summary: String,
    pub group: String,
    #[serde(default)]
    pub stage: Option<serde_json::Value>,
    pub updated: String,
    pub sections: Vec<WikiSection>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct WikiSection {
    pub id: String,
    pub heading: String,
    pub blocks: Vec<serde_json::Value>,
}

pub struct BookMeta {
    pub key: &'static str,
    pub name: &'static str,
    pub desc: &'static str,
    pub guide_sub: &'static str,
    pub stage_sub: &'static str,
    pub icon: &'static str,
}

pub fn book_meta(raw: &str) -> Option<BookMeta> {
    BOOKS.iter().find(|b| b.0 == raw).map(|b| BookMeta {
        key: b.0,
        name: b.1,
        desc: b.2,
        guide_sub: b.3,
        stage_sub: b.4,
        icon: b.5,
    })
}

pub fn is_valid_slug(slug: &str) -> bool {
    if slug == "index" || slug.is_empty() || slug.len() > 40 {
        return false;
    }
    let bytes = slug.as_bytes();
    (bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit())
        && bytes
            .iter()
            .all(|&b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

pub fn is_valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 40
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

pub fn is_valid_date(d: &str) -> bool {
    let b = d.as_bytes();
    b.len() == 10
        && b[4] == b'-'
        && b[7] == b'-'
        && b[..4].iter().all(|c| c.is_ascii_digit())
        && b[5..7].iter().all(|c| c.is_ascii_digit())
        && b[8..10].iter().all(|c| c.is_ascii_digit())
}

pub fn inline_markup(raw: &str) -> String {
    let escaped = escape_html(raw);
    let mut out = String::with_capacity(escaped.len());
    let mut parts = escaped.split('`');
    let mut odd = false;
    while let Some(part) = parts.next() {
        if !odd {
            out.push_str(part);
        } else if let Some(_) = parts.clone().next().or(Some("")) {
            let _ = write!(out, "<code>{part}</code>");
        }
        odd = !odd;
    }
    out
}

pub fn load_book_index(repo_root: &Path, book: &str) -> Result<WikiIndex, String> {
    let meta = book_meta(book).ok_or_else(|| "unknown wiki book".to_string())?;
    let wiki_root = repo_root.join("wiki").join(meta.key);
    let idx_path = wiki_root.join("index.json");
    let raw = std::fs::read_to_string(&idx_path)
        .map_err(|e| format!("failed to read wiki index {}: {e}", idx_path.display()))?;
    let idx: WikiIndex =
        serde_json::from_str(&raw).map_err(|e| format!("invalid wiki index json: {e}"))?;
    Ok(idx)
}

pub fn load_article(repo_root: &Path, book: &str, slug: &str) -> Result<WikiArticle, String> {
    let meta = book_meta(book).ok_or_else(|| "unknown wiki book".to_string())?;
    if !is_valid_slug(slug) {
        return Err("invalid wiki slug".to_string());
    }
    let path = repo_root
        .join("wiki")
        .join(meta.key)
        .join(format!("{slug}.json"));
    let raw = std::fs::read_to_string(&path)
        .map_err(|e| format!("wiki article not found {}: {e}", path.display()))?;
    let art: WikiArticle =
        serde_json::from_str(&raw).map_err(|e| format!("invalid wiki json: {e}"))?;
    validate_article(meta.key, &art)?;
    Ok(art)
}

pub fn validate_article(book: &str, art: &WikiArticle) -> Result<(), String> {
    let _ = book;
    if !is_valid_slug(&art.slug) {
        return Err("invalid article slug".to_string());
    }
    if !matches!(art.group.as_str(), "guide" | "stage") {
        return Err(format!("invalid group: {}", art.group));
    }
    if !is_valid_date(&art.updated) {
        return Err(format!("invalid updated date: {}", art.updated));
    }
    for sec in &art.sections {
        if !is_valid_id(&sec.id) {
            return Err(format!("invalid section id: {}", sec.id));
        }
        for block in &sec.blocks {
            let btype = block
                .get("type")
                .and_then(|v| v.as_str())
                .ok_or_else(|| "missing block type".to_string())?;
            if !matches!(
                btype,
                "p" | "list" | "steps" | "table" | "code" | "callout" | "terms" | "refs" | "link" | "checklist"
            ) {
                return Err(format!("unknown block type: {btype}"));
            }
        }
    }
    Ok(())
}

pub fn render_block(block: &serde_json::Value) -> Result<String, String> {
    let btype = block
        .get("type")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "missing block type".to_string())?;
    match btype {
        "p" => {
            let text = block
                .get("text")
                .and_then(|v| v.as_str())
                .ok_or_else(|| "p missing text".to_string())?;
            Ok(format!("<p>{}</p>", inline_markup(text)))
        }
        "list" | "steps" => {
            let items = block
                .get("items")
                .and_then(|v| v.as_array())
                .ok_or_else(|| format!("{btype} missing items"))?;
            let tag = if btype == "steps" { "ol" } else { "ul" };
            let cls = if btype == "steps" { "wiki-steps" } else { "wiki-list" };
            let mut out = format!(r#"<{tag} class="{cls}">"#);
            for item in items {
                let s = item
                    .as_str()
                    .ok_or_else(|| format!("{btype} item not string"))?;
                let _ = write!(out, "<li>{}</li>", inline_markup(s));
            }
            let _ = write!(out, "</{tag}>");
            Ok(out)
        }
        "code" => {
            let text = block
                .get("text")
                .and_then(|v| v.as_str())
                .ok_or_else(|| "code missing text".to_string())?;
            Ok(format!(
                r#"<pre class="wiki-code"><code>{}</code></pre>"#,
                escape_html(text)
            ))
        }
        "callout" => {
            let kind = block.get("kind").and_then(|v| v.as_str()).unwrap_or("term");
            let safe_kind = match kind {
                "term" | "how" | "why" | "risk" | "check" | "try" => kind,
                _ => "term",
            };
            let title = block.get("title").and_then(|v| v.as_str()).unwrap_or("");
            let text = block
                .get("text")
                .and_then(|v| v.as_str())
                .ok_or_else(|| "callout missing text".to_string())?;
            let title_html = if title.is_empty() {
                String::new()
            } else {
                format!(
                    r#"<p class="wiki-callout__title">{}</p>"#,
                    inline_markup(title)
                )
            };
            Ok(format!(
                r#"<aside class="wiki-callout wiki-callout--{safe_kind}">{title_html}<p class="wiki-callout__text">{}</p></aside>"#,
                inline_markup(text)
            ))
        }
        "table" => {
            let headers = block
                .get("header")
                .and_then(|v| v.as_array())
                .ok_or_else(|| "table missing header".to_string())?;
            let rows = block
                .get("rows")
                .and_then(|v| v.as_array())
                .ok_or_else(|| "table missing rows".to_string())?;
            let mut out = String::from(r#"<div class="table-wrap"><table class="files"><thead><tr>"#);
            for h in headers {
                let hs = h.as_str().unwrap_or("");
                let _ = write!(out, r#"<th scope="col">{}</th>"#, inline_markup(hs));
            }
            out.push_str("</tr></thead><tbody>");
            for r in rows {
                let cells = r.as_array().ok_or_else(|| "table row not array".to_string())?;
                out.push_str("<tr>");
                for c in cells {
                    let cs = c.as_str().unwrap_or("");
                    let _ = write!(out, "<td>{}</td>", inline_markup(cs));
                }
                out.push_str("</tr>");
            }
            out.push_str("</tbody></table></div>");
            Ok(out)
        }
        "terms" => {
            let items = block
                .get("items")
                .and_then(|v| v.as_array())
                .ok_or_else(|| "terms missing items".to_string())?;
            let mut out = String::from(r#"<dl class="wiki-terms">"#);
            for item in items {
                let term = item.get("term").and_then(|v| v.as_str()).unwrap_or("");
                let def = item
                    .get("def")
                    .or_else(|| item.get("desc"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let _ = write!(
                    out,
                    "<dt>{}</dt><dd>{}</dd>",
                    inline_markup(term),
                    inline_markup(def)
                );
            }
            out.push_str("</dl>");
            Ok(out)
        }
        "refs" => {
            let items = block
                .get("items")
                .and_then(|v| v.as_array())
                .ok_or_else(|| "refs missing items".to_string())?;
            let mut out = String::from(r#"<ul class="wiki-refs">"#);
            for item in items {
                if let Some(s) = item.as_str() {
                    let _ = write!(out, "<li>{}</li>", inline_markup(s));
                } else {
                    let doc = item.get("doc").and_then(|v| v.as_str()).unwrap_or("");
                    let sec = item.get("section").and_then(|v| v.as_str()).unwrap_or("");
                    let note = item.get("note").and_then(|v| v.as_str()).unwrap_or("");
                    let _ = write!(
                        out,
                        "<li><code>{}</code> {} {}</li>",
                        escape_html(doc),
                        escape_html(sec),
                        inline_markup(note)
                    );
                }
            }
            out.push_str("</ul>");
            Ok(out)
        }
        "link" => {
            let book = block
                .get("book")
                .and_then(|v| v.as_str())
                .filter(|b| book_meta(b).is_some())
                .unwrap_or(LEGACY_BOOK);
            let slug = block.get("slug").and_then(|v| v.as_str()).unwrap_or("");
            let label = block.get("label").and_then(|v| v.as_str()).unwrap_or(slug);
            let href = if is_valid_slug(slug) {
                format!("/tbox/wiki/{book}/{slug}")
            } else {
                format!("/tbox/wiki/{book}")
            };
            Ok(format!(
                r#"<p class="wiki-link-row"><a class="btn btn--quiet" href="{href}">{}</a></p>"#,
                inline_markup(label)
            ))
        }
        "checklist" => {
            let rounds = block
                .get("rounds")
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default();
            let items = block
                .get("items")
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default();
            let mut out = String::from(r#"<div class="table-wrap"><table class="files"><thead><tr><th scope="col">항목</th>"#);
            for r in &rounds {
                let rs = r.as_str().unwrap_or("");
                let _ = write!(out, r#"<th scope="col">{}</th>"#, escape_html(rs));
            }
            out.push_str("</tr></thead><tbody>");
            for item in &items {
                let label = item.get("label").and_then(|v| v.as_str()).unwrap_or("");
                let marks = item
                    .get("marks")
                    .and_then(|v| v.as_array())
                    .cloned()
                    .unwrap_or_default();
                let _ = write!(out, "<tr><td>{}</td>", inline_markup(label));
                for m in marks {
                    let sym = match m.as_str().unwrap_or("") {
                        "pass" | "ok" => "O",
                        "fail" => "X",
                        "partial" => "△",
                        "na" | "-" => "—",
                        other => other,
                    };
                    let _ = write!(out, "<td>{}</td>", escape_html(sym));
                }
                out.push_str("</tr>");
            }
            out.push_str("</tbody></table></div>");
            Ok(out)
        }
        other => Err(format!("unknown block type: {other}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inline_markup_escapes_before_code_tags() {
        let out = inline_markup("Run `<script>alert(1)</script>` safely & cleanly");
        assert!(out.contains("<code>&lt;script&gt;alert(1)&lt;/script&gt;</code>"));
        assert!(out.contains("&amp; cleanly"));
        assert!(!out.contains("<script>"));
    }
}

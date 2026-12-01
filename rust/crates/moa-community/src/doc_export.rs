use std::collections::HashSet;
use std::fmt;
use std::io::{Cursor, Write};

use moa_web::html::escape_html;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

use crate::anon::community_page_is_anon;
use crate::authz::PageRow;
use crate::doc_markdown::{markdown_link, render_markdown, safe_href};
use crate::doc_render::{render_doc_html, RenderContext};

pub const MAX_PAGES: usize = 200;
pub const MAX_BYTES: usize = 20_971_520;

const META_KEYS: [&str; 11] = [
    "title",
    "kind",
    "source",
    "exported_at",
    "owner",
    "status",
    "tags",
    "verify_state",
    "verified_by",
    "verified_at",
    "verify_expires",
];

const LABELS: [(&str, &str); 10] = [
    ("kind", "문서 종류"),
    ("source", "원본"),
    ("exported_at", "내보낸 시각"),
    ("owner", "소유자"),
    ("status", "상태"),
    ("tags", "태그"),
    ("verify_state", "검증 상태"),
    ("verified_by", "확인한 사람"),
    ("verified_at", "확인한 시각"),
    ("verify_expires", "유효 기한"),
];

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportMeta {
    pub title: Option<String>,
    pub kind: Option<String>,
    pub source: Option<String>,
    pub exported_at: Option<String>,
    pub owner: Option<String>,
    pub status: Option<String>,
    pub tags: Option<Vec<String>>,
    pub verify_state: Option<String>,
    pub verified_by: Option<String>,
    pub verified_at: Option<String>,
    pub verify_expires: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportIndexEntry {
    pub title: String,
    pub path: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportZipFile {
    pub path: String,
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExportError {
    InvalidArgument(&'static str),
    TooLarge,
    Zip(String),
}

impl fmt::Display for ExportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidArgument(msg) => write!(f, "{msg}"),
            Self::TooLarge => write!(f, "too_large"),
            Self::Zip(msg) => write!(f, "zip error: {msg}"),
        }
    }
}

impl std::error::Error for ExportError {}

/// Matches `tbox_person_label()` in `src/bootstrap.php`.
pub fn tbox_person_label(display_name: Option<&str>, username: &str) -> String {
    match display_name.map(str::trim) {
        Some(name) if !name.is_empty() => format!("{name} ({username})"),
        _ => username.to_string(),
    }
}

/// Renders Markdown export with YAML front matter (`DocExport::markdown()`).
pub fn export_markdown(doc: &Value, meta: &ExportMeta, ctx: &RenderContext) -> String {
    format!("{}\n{}", front_matter(meta), render_markdown(doc, ctx))
}

fn json_yaml_string(val: &str) -> String {
    let raw = serde_json::to_string(val).unwrap_or_else(|_| "\"\"".to_string());
    // Mirror PHP JSON_HEX_TAG | JSON_HEX_AMP | JSON_HEX_APOS
    raw.replace('<', "\\u003C")
        .replace('>', "\\u003E")
        .replace('&', "\\u0026")
        .replace('\'', "\\u0027")
}

fn meta_value(key: &str, meta: &ExportMeta) -> Option<String> {
    match key {
        "title" => meta.title.clone(),
        "kind" => meta
            .kind
            .as_deref()
            .map(|k| if k == "procedure" { "procedure" } else { "page" }.to_string()),
        "source" => meta.source.clone(),
        "exported_at" => meta.exported_at.clone(),
        "owner" => meta.owner.clone(),
        "status" => meta.status.clone(),
        "tags" => meta.tags.as_ref().map(|t| t.join(", ")),
        "verify_state" => meta.verify_state.clone(),
        "verified_by" => meta.verified_by.clone(),
        "verified_at" => meta.verified_at.clone(),
        "verify_expires" => meta.verify_expires.clone(),
        _ => None,
    }
}

/// Builds YAML front matter matching `DocExport::frontMatter()`.
pub fn front_matter(meta: &ExportMeta) -> String {
    let mut out = String::from("---\n");
    for key in META_KEYS {
        if let Some(val) = meta_value(key, meta) {
            out.push_str(&format!("{key}: {}\n", json_yaml_string(&val)));
        }
    }
    out.push_str("---\n");
    out
}

/// Renders a standalone sandboxed HTML document (`DocExport::html()`).
pub fn export_html(
    doc: &Value,
    meta: &ExportMeta,
    ctx: &RenderContext,
    fixed_css: &str,
) -> Result<String, ExportError> {
    if fixed_css.to_ascii_lowercase().contains("</style") {
        return Err(ExportError::InvalidArgument("invalid_export_stylesheet"));
    }
    let mut export_ctx = ctx.clone();
    export_ctx.export = true;
    let title = meta.title.as_deref().unwrap_or("");
    Ok(format!(
        "<!doctype html><html lang=\"ko\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
         <meta http-equiv=\"Content-Security-Policy\" content=\"default-src &#039;none&#039;; style-src &#039;unsafe-inline&#039;\">\
         <meta name=\"referrer\" content=\"no-referrer\"><title>{}</title><style>{fixed_css}</style></head>\
         <body><main>{}{}</main></body></html>",
        escape_html(title),
        metadata_html(meta),
        render_doc_html(doc, &export_ctx)
    ))
}

/// Renders metadata header block matching `DocExport::metadataHtml()`.
pub fn metadata_html(meta: &ExportMeta) -> String {
    let title = meta.title.as_deref().unwrap_or("");
    let mut out = format!(
        "<header class=\"doc\"><h1 class=\"doc-h1\">{}</h1><dl>",
        escape_html(title)
    );
    for (key, label) in LABELS {
        let Some(mut value) = meta_value(key, meta) else {
            continue;
        };
        if value.is_empty() {
            continue;
        }
        if key == "kind" {
            value = if value == "procedure" {
                "절차서".to_string()
            } else {
                "일반 문서".to_string()
            };
        } else if key == "verify_state" {
            value = match value.as_str() {
                "verified" => "검증됨".to_string(),
                "expired" => "검증 만료".to_string(),
                "none" => "검증 없음".to_string(),
                _ => value,
            };
        } else if key == "status" {
            value = match value.as_str() {
                "todo" => "할 일".to_string(),
                "doing" => "진행 중".to_string(),
                "review" => "검토".to_string(),
                "done" => "완료".to_string(),
                "hold" => "보류".to_string(),
                _ => value,
            };
        }
        let mut text = escape_html(&value);
        if key == "source" {
            if let Some(safe) = safe_href(Some(&value)) {
                text = format!(
                    "<a href=\"{}\" rel=\"noopener noreferrer\">{text}</a>",
                    escape_html(&safe)
                );
            }
        }
        out.push_str(&format!("<dt>{}</dt><dd>{text}</dd>", escape_html(label)));
    }
    out.push_str("</dl></header>");
    out
}

fn is_unicode_c(ch: char) -> bool {
    ch.is_control()
        || matches!(
            ch,
            '\u{200B}'..='\u{200F}'
                | '\u{2028}'..='\u{202F}'
                | '\u{2060}'..='\u{206F}'
                | '\u{FEFF}'
        )
}

fn is_windows_reserved(name: &str) -> bool {
    let head = name.split('.').next().unwrap_or(name);
    let upper = head.to_ascii_uppercase();
    if matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL") {
        return true;
    }
    if upper.len() == 4 && (upper.starts_with("COM") || upper.starts_with("LPT")) {
        return matches!(upper.as_bytes()[3], b'1'..=b'9');
    }
    false
}

/// Sanitizes a page title into a cross-platform safe filename stem (`DocExport::safeName()`).
pub fn safe_name(title: &str, limit: usize) -> String {
    let no_ctrl: String = title.chars().filter(|&c| !is_unicode_c(c)).collect();
    let replaced: String = no_ctrl
        .chars()
        .map(|c| {
            if matches!(c, '\\' | '/' | ':' | '"' | '<' | '>' | '|' | '?' | '*') {
                '-'
            } else {
                c
            }
        })
        .collect();

    // Collapse runs of 2+ dots into '-'
    let mut collapsed = String::with_capacity(replaced.len());
    let mut dot_run = 0usize;
    for ch in replaced.chars() {
        if ch == '.' {
            dot_run += 1;
        } else {
            if dot_run == 1 {
                collapsed.push('.');
            } else if dot_run >= 2 {
                collapsed.push('-');
            }
            dot_run = 0;
            collapsed.push(ch);
        }
    }
    if dot_run == 1 {
        collapsed.push('.');
    } else if dot_run >= 2 {
        collapsed.push('-');
    }

    let trim_chars = |c: char| matches!(c, '.' | ' ' | '\t' | '\n' | '\r' | '\0' | '\x0B');
    let mut name: String = collapsed
        .trim_matches(trim_chars)
        .chars()
        .take(limit.max(1))
        .collect();
    name = name.trim_matches(|c: char| c == '.' || c == ' ').to_string();
    if name.is_empty() {
        name = "page".to_string();
    }
    if is_windows_reserved(&name) {
        name = format!("page-{name}");
    }
    name.chars().take(limit.max(1)).collect()
}

/// Builds a sanitized single-file export filename (`DocExport::filename()`).
pub fn filename(title: &str, format: &str) -> Result<String, ExportError> {
    if !matches!(format, "md" | "html" | "zip") {
        return Err(ExportError::InvalidArgument("invalid_export_format"));
    }
    let limit = 80usize.saturating_sub(format.len() + 1).max(1);
    Ok(format!("{}.{format}", safe_name(title, limit)))
}

/// Allocates a collision-free filename within a ZIP directory (`DocExport::uniqueName()`).
pub fn unique_name(
    title: &str,
    format: &str,
    used: &mut HashSet<String>,
    prefix: &str,
) -> Result<String, ExportError> {
    if !matches!(format, "md" | "html")
        || !prefix.bytes().all(|b| b.is_ascii_digit() || b == b'-')
    {
        return Err(ExportError::InvalidArgument("invalid_export_name"));
    }
    let mut n = 1usize;
    loop {
        let suffix = if n == 1 {
            String::new()
        } else {
            format!("-{n}")
        };
        let overhead = prefix.len() + suffix.len() + 1 + format.len();
        let limit = 80usize.saturating_sub(overhead).max(1);
        let leaf = format!("{}{suffix}.{format}", safe_name(title, limit));
        let full = format!("{prefix}{leaf}");
        let folded = leaf.to_lowercase();
        if used.insert(folded) {
            return Ok(full);
        }
        n += 1;
    }
}

fn rawurlencode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for &b in s.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Computes relative URL-encoded path between two ZIP archive paths (`DocExport::relativeHref()`).
pub fn relative_href(from_file: &str, to_file: &str) -> String {
    let mut from: Vec<&str> = from_file.split('/').collect();
    from.pop();
    let mut to: Vec<&str> = to_file.split('/').collect();
    while !from.is_empty() && !to.is_empty() && from[0] == to[0] {
        from.remove(0);
        to.remove(0);
    }
    let ups = "../".repeat(from.len());
    let encoded: Vec<String> = to.into_iter().map(rawurlencode).collect();
    format!("{ups}{}", encoded.join("/"))
}

/// Builds the README.md or index.html entry for a multi-page tree ZIP export (`DocExport::index()`).
pub fn export_index(
    entries: &[ExportIndexEntry],
    skipped: usize,
    format: &str,
    fixed_css: &str,
) -> Result<String, ExportError> {
    let summary = format!(
        "내보낸 페이지 {}개 · 볼 수 없어 빠진 페이지 {}개",
        entries.len(),
        skipped
    );
    if format == "md" {
        let mut out = format!("# 내보낸 문서\n\n{summary}\n\n");
        for e in entries {
            let href = relative_href("README.md", &e.path);
            out.push_str(&format!("- {}\n", markdown_link(&e.title, Some(&href))));
        }
        out.push_str("\n첨부 파일은 링크로 제공됩니다. 열람할 때 사이트에서 권한을 확인합니다.\n");
        return Ok(out);
    }
    if format != "html" || fixed_css.to_ascii_lowercase().contains("</style") {
        return Err(ExportError::InvalidArgument("invalid_export_index"));
    }
    let mut out = format!(
        "<!doctype html><html lang=\"ko\"><head><meta charset=\"utf-8\">\
         <meta http-equiv=\"Content-Security-Policy\" content=\"default-src &#039;none&#039;; style-src &#039;unsafe-inline&#039;\">\
         <meta name=\"referrer\" content=\"no-referrer\"><meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
         <title>내보낸 문서</title><style>{fixed_css}</style></head><body><main><h1>내보낸 문서</h1><p>{}</p><ul>",
        escape_html(&summary)
    );
    for e in entries {
        let href = relative_href("index.html", &e.path);
        out.push_str(&format!(
            "<li><a href=\"{}\">{}</a></li>",
            escape_html(&href),
            escape_html(&e.title)
        ));
    }
    out.push_str("</ul><p>첨부 파일은 링크로 제공됩니다. 열람할 때 사이트에서 권한을 확인합니다.</p></main></body></html>");
    Ok(out)
}

/// Builds an in-memory ZIP archive from exported files, enforcing `MAX_PAGES` and `MAX_BYTES`.
pub fn build_export_zip(files: &[ExportZipFile]) -> Result<Vec<u8>, ExportError> {
    if files.len() > MAX_PAGES + 1 {
        return Err(ExportError::TooLarge);
    }
    let total_raw: usize = files.iter().map(|f| f.bytes.len()).sum();
    if total_raw > MAX_BYTES {
        return Err(ExportError::TooLarge);
    }

    let cursor = Cursor::new(Vec::new());
    let mut writer = ZipWriter::new(cursor);
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);

    for f in files {
        writer
            .start_file(&f.path, options)
            .map_err(|e| ExportError::Zip(e.to_string()))?;
        writer
            .write_all(&f.bytes)
            .map_err(|e| ExportError::Zip(e.to_string()))?;
    }
    let finished = writer.finish().map_err(|e| ExportError::Zip(e.to_string()))?;
    let bytes = finished.into_inner();
    if bytes.len() > MAX_BYTES {
        return Err(ExportError::TooLarge);
    }
    Ok(bytes)
}

// ─── Export Helpers (export_helpers.php) ─────────────────────────────────────

/// Builds a full trusted export URL from configured `APP_URL` (`community_export_url()`).
pub fn export_url(app_url: &str, path: &str) -> Result<String, ExportError> {
    let base = app_url.trim_end_matches('/');
    if base.is_empty() {
        return Ok(path.to_string());
    }
    if base
        .bytes()
        .any(|b| b <= 0x20 || b == 0x7f || b == b'\\')
    {
        return Err(ExportError::InvalidArgument(
            "내보내기 사이트 주소 설정을 확인해 주세요",
        ));
    }
    let Some((scheme, rest)) = base.split_once("://") else {
        return Err(ExportError::InvalidArgument(
            "내보내기 사이트 주소 설정을 확인해 주세요",
        ));
    };
    if !matches!(scheme, "http" | "https")
        || rest.is_empty()
        || rest.contains('@')
        || rest.contains('?')
        || rest.contains('#')
    {
        return Err(ExportError::InvalidArgument(
            "내보내기 사이트 주소 설정을 확인해 주세요",
        ));
    }
    let host = rest.split('/').next().unwrap_or("");
    if host.is_empty() {
        return Err(ExportError::InvalidArgument(
            "내보내기 사이트 주소 설정을 확인해 주세요",
        ));
    }
    Ok(format!("{base}{path}"))
}

/// Clears `t` and `code` text payloads before extracting references (`community_export_reference_doc()`).
pub fn export_reference_doc(value: &Value) -> Value {
    match value {
        Value::Array(arr) => Value::Array(arr.iter().map(export_reference_doc).collect()),
        Value::Object(map) => {
            let mut out = serde_json::Map::with_capacity(map.len());
            for (k, v) in map {
                if (k == "t" || k == "code") && v.is_string() {
                    out.insert(k.clone(), Value::String(String::new()));
                } else if v.is_array() || v.is_object() {
                    out.insert(k.clone(), export_reference_doc(v));
                } else {
                    out.insert(k.clone(), v.clone());
                }
            }
            Value::Object(out)
        }
        other => other.clone(),
    }
}

/// Builds `ExportMeta` while redacting anonymous-board and hidden-form identities (`community_export_meta()`).
#[allow(clippy::too_many_arguments)]
pub fn export_meta(
    row: &PageRow,
    title: &str,
    public_id: &str,
    page_kind: &str,
    status: &str,
    tags: Vec<String>,
    owner_username: &str,
    owner_display_name: Option<&str>,
    now: &str,
    app_url: &str,
    hide_form_identity: bool,
    verify_state: Option<String>,
    verified_by_name: Option<String>,
    verified_at: Option<String>,
    verify_expires: Option<String>,
) -> Result<ExportMeta, ExportError> {
    let anon = community_page_is_anon(row);
    let (eff_owner, eff_display) = if anon {
        ("익명게시판", None)
    } else if hide_form_identity && row.space_kind != "personal" {
        ("", None)
    } else {
        (owner_username, owner_display_name)
    };
    let source = export_url(app_url, &format!("/community/p/{public_id}"))?;
    Ok(ExportMeta {
        title: Some(title.to_string()),
        kind: Some(page_kind.to_string()),
        source: Some(source),
        exported_at: Some(now.to_string()),
        owner: Some(tbox_person_label(eff_display, eff_owner)),
        status: Some(status.to_string()),
        tags: Some(tags),
        verify_state,
        verified_by: if anon { None } else { verified_by_name },
        verified_at,
        verify_expires,
    })
}

pub const EXPORT_TOO_LARGE_MSG: &str =
    "한 번에 200개 문서, 20MB까지 내보낼 수 있습니다. 하위 페이지를 나누어 내보내 주세요.";

/// HTTP response headers for downloaded export artifacts (`community_export_headers()`).
pub fn export_headers(name: &str, format: &str) -> Result<Vec<(&'static str, String)>, ExportError> {
    let content_type = match format {
        "md" => "text/markdown; charset=utf-8",
        "html" => "text/html; charset=utf-8",
        "zip" => "application/zip",
        _ => return Err(ExportError::InvalidArgument("invalid_export_format")),
    };
    Ok(vec![
        ("Content-Type", content_type.to_string()),
        (
            "Content-Disposition",
            format!(
                "attachment; filename=\"page.{format}\"; filename*=UTF-8''{}",
                rawurlencode(name)
            ),
        ),
        ("X-Content-Type-Options", "nosniff".to_string()),
        ("Cache-Control", "no-store".to_string()),
        ("Referrer-Policy", "no-referrer".to_string()),
        (
            "Content-Security-Policy",
            "default-src 'none'; style-src 'unsafe-inline'; sandbox".to_string(),
        ),
    ])
}

#[cfg(test)]
mod tests {
    use std::io::Read;

    use serde_json::json;

    use super::*;

    #[test]
    fn safe_name_and_unique_name_handle_windows_reserved_and_collisions() {
        assert_eq!(safe_name("CON.txt", 80), "page-CON.txt");
        assert_eq!(safe_name("../../etc/passwd", 80), "----etc-passwd");
        assert_eq!(safe_name("   ...  ", 80), "-");
        assert_eq!(safe_name("   .  ", 80), "page");
        assert_eq!(filename("회의록: Q4?", "md").unwrap(), "회의록- Q4-.md");

        let mut used = HashSet::new();
        assert_eq!(
            unique_name("Doc", "md", &mut used, "01-").unwrap(),
            "01-Doc.md"
        );
        assert_eq!(
            unique_name("doc", "md", &mut used, "02-").unwrap(),
            "02-doc-2.md"
        );
    }

    #[test]
    fn front_matter_and_html_export_are_inert() {
        let meta = ExportMeta {
            title: Some("A <B> & 'C'".to_string()),
            kind: Some("procedure".to_string()),
            source: Some("https://moa.example/community/p/1".to_string()),
            status: Some("doing".to_string()),
            tags: Some(vec!["보안".to_string(), "운영".to_string()]),
            verify_state: Some("verified".to_string()),
            ..Default::default()
        };
        let fm = front_matter(&meta);
        assert!(fm.contains("\\u003C"));
        assert!(fm.contains("\\u0026"));
        assert!(fm.contains("\\u0027"));

        let doc = json!({
            "schema": 1,
            "blocks": [{ "id": "00000000-0000-4000-8000-000000000001", "type": "paragraph", "text": [{ "t": "내용", "m": {} }] }]
        });
        let html = export_html(&doc, &meta, &RenderContext::default(), "body{margin:0}").unwrap();
        assert!(html.contains("default-src &#039;none&#039;; style-src &#039;unsafe-inline&#039;"));
        assert!(html.contains("<dd>절차서</dd>"));
        assert!(html.contains("<dd>진행 중</dd>"));
        assert!(html.contains("<dd>검증됨</dd>"));
        assert!(export_html(&doc, &meta, &RenderContext::default(), "</style><script>").is_err());
    }

    #[test]
    fn builds_valid_zip_and_computes_relative_hrefs() {
        assert_eq!(
            relative_href("01-root/sub.md", "02-other/한글.md"),
            "../02-other/%ED%95%9C%EA%B8%80.md"
        );
        let zip_bytes = build_export_zip(&[
            ExportZipFile {
                path: "README.md".to_string(),
                bytes: b"# Index".to_vec(),
            },
            ExportZipFile {
                path: "01-page.md".to_string(),
                bytes: b"hello".to_vec(),
            },
        ])
        .unwrap();

        let mut archive = zip::ZipArchive::new(Cursor::new(zip_bytes)).unwrap();
        assert_eq!(archive.len(), 2);
        let mut content = String::new();
        archive.by_name("01-page.md").unwrap().read_to_string(&mut content).unwrap();
        assert_eq!(content, "hello");
    }

    #[test]
    fn export_url_and_anon_meta_redaction() {
        assert_eq!(
            export_url("https://moa.qaredi.com/", "/community/p/1").unwrap(),
            "https://moa.qaredi.com/community/p/1"
        );
        assert!(export_url("javascript://evil", "/p/1").is_err());

        let anon_row = PageRow {
            space_kind: "board".to_string(),
            space_board_kind: "anonymous".to_string(),
            ..Default::default()
        };
        let meta = export_meta(
            &anon_row,
            "익명 글",
            "uuid-1",
            "page",
            "",
            vec![],
            "alice",
            Some("앨리스"),
            "2026-10-14T00:00:00Z",
            "https://moa.qaredi.com",
            false,
            Some("verified".to_string()),
            Some("관리자".to_string()),
            None,
            None,
        )
        .unwrap();
        assert_eq!(meta.owner.as_deref(), Some("익명게시판"));
        assert_eq!(meta.verified_by, None);
    }
}

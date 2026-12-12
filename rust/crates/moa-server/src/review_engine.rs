//! Pure-Rust document review engine: file validation, HTML/PPTX extraction,
//! safe HTML leaf-block text editing, optional headless rendering, Excalidraw
//! element sanitization, and Markdown/HTML feedback report building.
//!
//! Security rules:
//! - Never execute shells (`sh`/`bash`). External renderers (`pdftoppm`, `soffice`)
//!   are invoked only with explicit argument arrays and bounded waits.
//! - Reject `..` path traversal, symlinks escaping `STORAGE_DIR/review`, and
//!   oversized uploads (> 50 MiB).

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::fs;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use moa_core::upload::BLOCKED_EXT;
use moa_db::review::{
    ReviewDocRow, ReviewEditLogRow, ReviewPageRow, ReviewVersionCommentRow, ReviewVersionRow,
};
use moa_web::html::escape_html;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use uuid::Uuid;

pub const MAX_REVIEW_UPLOAD_BYTES: usize = 50 * 1024 * 1024;
pub const MAX_REVIEW_PAGES: usize = 500;
pub const MAX_ELEMENT_JSON_BYTES: usize = 65_536;
pub const MAX_BATCH_ELEMENTS: usize = 500;

pub const REVIEW_ALLOWED_EXT: &[&str] = &[
    "html", "htm", "pdf", "pptx", "ppt", "png", "jpg", "jpeg", "gif", "webp",
];

const ALLOWED_ELEMENT_TYPES: &[&str] = &[
    "rectangle",
    "diamond",
    "ellipse",
    "arrow",
    "line",
    "freedraw",
    "text",
    "frame",
];

const ALLOWED_ELEMENT_KEYS: &[&str] = &[
    "id",
    "type",
    "x",
    "y",
    "width",
    "height",
    "angle",
    "strokeColor",
    "backgroundColor",
    "fillStyle",
    "strokeWidth",
    "strokeStyle",
    "roughness",
    "opacity",
    "groupIds",
    "frameId",
    "index",
    "roundness",
    "seed",
    "version",
    "versionNonce",
    "isDeleted",
    "boundElements",
    "updated",
    "link",
    "locked",
    "text",
    "originalText",
    "fontSize",
    "fontFamily",
    "textAlign",
    "verticalAlign",
    "containerId",
    "autoResize",
    "lineHeight",
    "points",
    "lastCommittedPoint",
    "startBinding",
    "endBinding",
    "startArrowhead",
    "endArrowhead",
    "simulatePressure",
    "pressures",
    "polygon",
    "elbowed",
    "fixedSegments",
    "startIsSpecial",
    "endIsSpecial",
    "name",
];

#[derive(Debug, Clone)]
pub struct ValidatedReviewUpload {
    pub original_name: String,
    pub ext: String,
    pub file_kind: &'static str,
    pub sha256: String,
    pub byte_size: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct ExtractedPage {
    pub page_no: i32,
    pub label: String,
    pub title: String,
    pub width: i32,
    pub height: i32,
    pub image_rel_path: Option<String>,
    pub meta: Value,
}

#[derive(Debug, Clone, Serialize)]
pub struct HtmlBlockItem {
    pub block_id: String,
    pub tag: String,
    pub text: String,
    #[serde(skip)]
    pub inner_start: usize,
    #[serde(skip)]
    pub inner_end: usize,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct HtmlBlockPatchInput {
    pub block_id: String,
    pub new_text: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct HtmlBlockDiff {
    pub block_id: String,
    pub tag: String,
    pub old_text: String,
    pub new_text: String,
}

#[derive(Debug, Clone)]
pub struct SanitizedReviewElement {
    pub element_id: String,
    pub el_type: String,
    pub version: i32,
    pub version_nonce: i64,
    pub is_deleted: bool,
    pub data: Value,
}

pub fn is_valid_review_status(s: &str) -> bool {
    matches!(
        s,
        "unreviewed" | "skip" | "feedback" | "changes_requested" | "approved"
    )
}

pub fn is_valid_visibility(s: &str) -> bool {
    matches!(s, "private" | "team" | "company")
}

pub fn sha256_bytes_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex::encode(hasher.finalize())
}

pub fn sanitize_review_filename(raw: &str) -> Result<(String, String, &'static str), &'static str> {
    let base = raw.rsplit(['/', '\\']).next().unwrap_or("").trim();
    if base.is_empty() || base.chars().count() > 255 || base.chars().any(char::is_control) {
        return Err("파일 이름이 올바르지 않습니다");
    }
    if base == "." || base == ".." {
        return Err("파일 이름이 올바르지 않습니다");
    }
    let segments: Vec<&str> = base.split('.').collect();
    if segments.len() < 2 {
        return Err("확장자가 없는 파일은 업로드할 수 없습니다");
    }
    let ext = segments.last().unwrap_or(&"").to_ascii_lowercase();
    if !REVIEW_ALLOWED_EXT.contains(&ext.as_str()) {
        return Err("HTML · PDF · PPT(PPTX) · 이미지 파일만 리뷰로 올릴 수 있습니다");
    }
    for seg in &segments[..segments.len() - 1] {
        let low = seg.to_ascii_lowercase();
        if !low.is_empty() && BLOCKED_EXT.contains(&low.as_str()) {
            return Err("허용되지 않는 이중 확장자입니다");
        }
    }
    let kind = match ext.as_str() {
        "html" | "htm" => "html",
        "pdf" => "pdf",
        "pptx" => "pptx",
        "ppt" => "ppt",
        _ => "image",
    };
    Ok((base.to_string(), ext, kind))
}

fn contains_ascii_ignore_case(haystack: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() || haystack.len() < needle.len() {
        return false;
    }
    haystack
        .windows(needle.len())
        .any(|w| w.eq_ignore_ascii_case(needle))
}

fn has_pdf_active_markers(bytes: &[u8]) -> bool {
    for pat in [
        b"/JavaScript".as_slice(),
        b"/JS".as_slice(),
        b"/OpenAction".as_slice(),
        b"/Launch".as_slice(),
        b"/SubmitForm".as_slice(),
        b"/RichMedia".as_slice(),
    ] {
        if contains_ascii_ignore_case(bytes, pat) {
            return true;
        }
    }
    false
}

pub fn validate_review_upload(
    raw_name: &str,
    bytes: &[u8],
) -> Result<ValidatedReviewUpload, &'static str> {
    if bytes.is_empty() {
        return Err("빈 파일은 업로드할 수 없습니다");
    }
    if bytes.len() > MAX_REVIEW_UPLOAD_BYTES {
        return Err("파일 크기는 50MB 이하여야 합니다");
    }
    let (original_name, ext, file_kind) = sanitize_review_filename(raw_name)?;

    match ext.as_str() {
        "pdf" => {
            if !bytes.starts_with(b"%PDF-") {
                return Err("PDF 파일 형식이 올바르지 않습니다");
            }
            if has_pdf_active_markers(bytes) {
                return Err("능동 스크립트가 포함된 PDF는 업로드할 수 없습니다");
            }
        }
        "png" => {
            if !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
                return Err("PNG 파일 형식이 올바르지 않습니다");
            }
        }
        "jpg" | "jpeg" => {
            if !bytes.starts_with(b"\xff\xd8\xff") {
                return Err("JPEG 파일 형식이 일치하지 않습니다");
            }
        }
        "gif" => {
            if !(bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a")) {
                return Err("GIF 파일 형식이 일치하지 않습니다");
            }
        }
        "webp" => {
            if !(bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP") {
                return Err("WebP 파일 형식이 일치하지 않습니다");
            }
        }
        "ppt" => {
            if !bytes.starts_with(b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1") {
                return Err("PPT 파일 형식이 일치하지 않습니다");
            }
        }
        "pptx" => {
            if !(bytes.starts_with(b"PK\x03\x04") || bytes.starts_with(b"PK\x05\x06")) {
                return Err("PPTX 파일 형식이 올바르지 않습니다");
            }
            let cur = std::io::Cursor::new(bytes);
            let mut zip = zip::ZipArchive::new(cur).map_err(|_| "PPTX 압축을 읽을 수 없습니다")?;
            if zip.len() > 4000 {
                return Err("PPTX 내부 항목 수가 너무 많습니다");
            }
            let mut has_presentation = false;
            let mut total_uncompressed: u64 = 0;
            for i in 0..zip.len() {
                let mut entry = zip.by_index(i).map_err(|_| "PPTX 항목을 읽을 수 없습니다")?;
                let ename = entry.name().to_string();
                let ename_low = ename.to_ascii_lowercase();
                if ename.starts_with('/') || ename.starts_with('\\') || ename.contains("..") {
                    return Err("PPTX 경로가 올바르지 않습니다");
                }
                if ename_low.contains("vbaproject.bin") || ename_low.ends_with(".vba") {
                    return Err("매크로가 포함된 PPTX 파일은 업로드할 수 없습니다");
                }
                let esize = entry.size();
                if esize > 64 * 1024 * 1024 {
                    return Err("PPTX 내부 단일 항목 크기가 허용 한도를 초과했습니다");
                }
                total_uncompressed = total_uncompressed.saturating_add(esize);
                if total_uncompressed > 150 * 1024 * 1024 {
                    return Err("PPTX 압축 해제 크기가 허용 한도를 초과했습니다");
                }
                if ename_low == "ppt/presentation.xml" {
                    has_presentation = true;
                }
                if ename_low.ends_with(".rels") {
                    let mut rel_xml = String::new();
                    let _ = entry.by_ref().take(256 * 1024).read_to_string(&mut rel_xml);
                    let rel_low = rel_xml.to_ascii_lowercase();
                    if rel_low.contains("targetmode=\"external\"")
                        && (rel_low.contains("file:")
                            || rel_low.contains("smb:")
                            || rel_low.contains("\\\\\\\\"))
                    {
                        return Err("외부 로컬 경로 참조가 포함된 PPTX는 업로드할 수 없습니다");
                    }
                }
            }
            if !has_presentation {
                return Err("올바른 PowerPoint(.pptx) 파일이 아닙니다");
            }
        }
        "html" | "htm" => {
            let sliced = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
            if sliced.contains(&0) {
                return Err("HTML 파일에 잘못된 제어 문자가 포함되어 있습니다");
            }
            let txt = std::str::from_utf8(sliced).map_err(|_| "HTML은 UTF-8 인코딩이어야 합니다")?;
            if !txt.contains('<') {
                return Err("HTML 마크업이 확인되지 않습니다");
            }
        }
        _ => return Err("지원하지 않는 파일 형식입니다"),
    }

    Ok(ValidatedReviewUpload {
        original_name,
        ext,
        file_kind,
        sha256: sha256_bytes_hex(bytes),
        byte_size: bytes.len() as i64,
    })
}

pub fn review_root_dir(storage_dir: &Path) -> PathBuf {
    storage_dir.join("review")
}

pub fn safe_review_resolve(storage_dir: &Path, rel: &str) -> Result<PathBuf, &'static str> {
    if rel.is_empty() || rel.contains('\0') || rel.contains('\\') || rel.starts_with('/') {
        return Err("invalid_path");
    }
    let rel_path = Path::new(rel);
    for comp in rel_path.components() {
        match comp {
            Component::Normal(_) => {}
            _ => return Err("invalid_path"),
        }
    }
    let root = review_root_dir(storage_dir);
    let candidate = root.join(rel_path);
    let mut probe = Some(candidate.as_path());
    while let Some(cur) = probe {
        if let Ok(meta) = fs::symlink_metadata(cur) {
            if meta.file_type().is_symlink() {
                return Err("symlink_rejected");
            }
        }
        if cur == root.as_path() {
            break;
        }
        probe = cur.parent();
    }
    if root.exists() && candidate.exists() {
        let canon_root = fs::canonicalize(&root).map_err(|_| "io")?;
        let canon_cand = fs::canonicalize(&candidate).map_err(|_| "io")?;
        if !canon_cand.starts_with(&canon_root) {
            return Err("path_escape");
        }
    }
    Ok(candidate)
}

pub fn atomic_write_review_file(path: &Path, bytes: &[u8]) -> Result<(), std::io::Error> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let fname = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("review");
    let tmp = path.with_file_name(format!(".{fname}.tmp-{}", Uuid::new_v4()));
    fs::write(&tmp, bytes)?;
    fs::rename(&tmp, path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o640));
    }
    Ok(())
}

fn find_tag_close(s: &str, gt_after_open_end: usize) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut i = gt_after_open_end;
    let mut quote: Option<u8> = None;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = quote {
            if b == q {
                quote = None;
            }
        } else if b == b'"' || b == b'\'' {
            quote = Some(b);
        } else if b == b'>' {
            return Some(i);
        }
        i += 1;
    }
    None
}

fn find_attr_value(tag_head: &str, attr_name: &str) -> Option<String> {
    let lower = tag_head.to_ascii_lowercase();
    let needle = format!("{attr_name}=");
    let pos = lower.find(&needle)?;
    let rest = &tag_head[pos + needle.len()..];
    let bytes = rest.as_bytes();
    if bytes.is_empty() {
        return None;
    }
    let q = bytes[0];
    if q == b'"' || q == b'\'' {
        let end = rest[1..].find(q as char)?;
        return Some(rest[1..1 + end].to_string());
    }
    let end = rest.find(|c: char| c.is_whitespace() || c == '>').unwrap_or(rest.len());
    Some(rest[..end].to_string())
}

fn decode_basic_entities(s: &str) -> String {
    s.replace("&nbsp;", " ")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

fn strip_tags_clean(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut in_tag = false;
    let mut prev_space = false;
    let normalized = raw
        .replace("<br>", "\n")
        .replace("<br/>", "\n")
        .replace("<br />", "\n")
        .replace("<BR>", "\n");
    for ch in normalized.chars() {
        if ch == '<' {
            in_tag = true;
            continue;
        }
        if ch == '>' {
            in_tag = false;
            if !prev_space && !out.ends_with('\n') {
                out.push(' ');
                prev_space = true;
            }
            continue;
        }
        if !in_tag {
            if ch == '\n' {
                out.push('\n');
                prev_space = true;
            } else if ch.is_whitespace() {
                if !prev_space {
                    out.push(' ');
                    prev_space = true;
                }
            } else {
                out.push(ch);
                prev_space = false;
            }
        }
    }
    decode_basic_entities(out.trim())
}

fn extract_first_heading_text(slice: &str) -> Option<String> {
    let lower = slice.to_ascii_lowercase();
    for tag in ["h1", "h2", "h3"] {
        let open_pat = format!("<{tag}");
        let mut idx = 0usize;
        while let Some(rel) = lower[idx..].find(&open_pat) {
            let start = idx + rel;
            let after = start + open_pat.len();
            let next_ch = slice.as_bytes().get(after).copied();
            if !matches!(next_ch, Some(b' ' | b'\t' | b'\r' | b'\n' | b'>')) {
                idx = after;
                continue;
            }
            if let Some(gt) = find_tag_close(slice, after) {
                let close_pat = format!("</{tag}>");
                if let Some(close_rel) = lower[gt + 1..].find(&close_pat) {
                    let text = strip_tags_clean(&slice[gt + 1..gt + 1 + close_rel]);
                    if !text.is_empty() {
                        return Some(text.chars().take(180).collect());
                    }
                }
            }
            idx = after;
        }
    }
    None
}

/// Finds `(start_byte, end_byte)` slices of `<section ...>...</section>` segments.
fn find_html_section_ranges(html: &str, require_slide_class: bool) -> Vec<(usize, usize)> {
    let lower = html.to_ascii_lowercase();
    let mut ranges = Vec::new();
    let mut pos = 0usize;

    while let Some(rel) = lower[pos..].find("<section") {
        let sec_start = pos + rel;
        let after = sec_start + 8;
        let next_b = lower.as_bytes().get(after).copied();
        if !matches!(next_b, Some(b' ' | b'\t' | b'\r' | b'\n' | b'>')) {
            pos = after;
            continue;
        }
        let Some(open_gt) = find_tag_close(html, after) else {
            break;
        };
        let open_tag = &html[sec_start..=open_gt];
        if require_slide_class {
            let cls = find_attr_value(open_tag, "class").unwrap_or_default();
            if !cls.split_whitespace().any(|c| c == "slide") {
                pos = open_gt + 1;
                continue;
            }
        }

        // Track nested <section ...> / </section> depth.
        let mut depth = 1usize;
        let mut cur = open_gt + 1;
        let mut sec_end = None;
        while cur < html.len() {
            let next_open = lower[cur..].find("<section").map(|r| cur + r);
            let next_close = lower[cur..].find("</section>").map(|r| cur + r);
            match (next_open, next_close) {
                (Some(o), Some(c)) if o < c => {
                    let nb = lower.as_bytes().get(o + 8).copied();
                    if matches!(nb, Some(b' ' | b'\t' | b'\r' | b'\n' | b'>')) {
                        if let Some(ogt) = find_tag_close(html, o + 8) {
                            depth += 1;
                            cur = ogt + 1;
                            continue;
                        }
                    }
                    cur = o + 8;
                }
                (_, Some(c)) => {
                    depth -= 1;
                    cur = c + "</section>".len();
                    if depth == 0 {
                        sec_end = Some(cur);
                        break;
                    }
                }
                _ => break,
            }
        }

        if let Some(end) = sec_end {
            ranges.push((sec_start, end));
            pos = end;
        } else {
            pos = open_gt + 1;
        }
    }
    ranges
}

pub fn page_ranges_for_html(html: &str) -> Vec<(usize, usize)> {
    let mut ranges = find_html_section_ranges(html, true);
    if ranges.is_empty() {
        ranges = find_html_section_ranges(html, false);
    }
    if ranges.is_empty() {
        let lower = html.to_ascii_lowercase();
        if let Some(b_start_rel) = lower.find("<body") {
            if let Some(gt) = find_tag_close(html, b_start_rel + 5) {
                let end = lower[gt + 1..]
                    .rfind("</body>")
                    .map(|r| gt + 1 + r)
                    .unwrap_or(html.len());
                ranges.push((gt + 1, end));
            }
        }
    }
    if ranges.is_empty() {
        ranges.push((0, html.len()));
    }
    ranges.truncate(MAX_REVIEW_PAGES);
    ranges
}

pub fn extract_html_pages(html: &str) -> Vec<ExtractedPage> {
    let ranges = page_ranges_for_html(html);
    let mut out = Vec::with_capacity(ranges.len());

    for (idx, (start, end)) in ranges.into_iter().enumerate() {
        let page_no = (idx + 1) as i32;
        let slice = &html[start..end];
        let label = find_attr_value(slice, "data-label")
            .unwrap_or_else(|| format!("페이지 {page_no}"));
        let title = extract_first_heading_text(slice).unwrap_or_else(|| {
            if label.is_empty() {
                format!("페이지 {page_no}")
            } else {
                label.clone()
            }
        });

        let mut widgets = Vec::new();
        for (pat, code) in [
            ("data-flip", "flip"),
            ("data-picker", "picker"),
            ("id=\"ms\"", "matching"),
            ("id=\"flow\"", "flow"),
            ("class=\"bud\"", "budget"),
            ("data-checks", "checks"),
            ("data-timer", "timer"),
            ("id=\"pool\"", "classify"),
            ("data-copy", "copy"),
            ("id=\"toastb\"", "toast"),
        ] {
            if slice.contains(pat) {
                widgets.push(code);
            }
        }

        out.push(ExtractedPage {
            page_no,
            label: decode_basic_entities(&label),
            title,
            width: 1360,
            height: 765,
            image_rel_path: None,
            meta: json!({
                "kind": "html_slide",
                "widgets": widgets,
                "interactive_count": widgets.len(),
            }),
        });
    }
    out
}

fn is_dangerous_uri_val(raw_val: &str) -> bool {
    let compact: String = decode_basic_entities(raw_val)
        .chars()
        .filter(|c| !c.is_whitespace() && !c.is_control())
        .collect::<String>()
        .to_ascii_lowercase();
    if compact.starts_with("javascript:") || compact.starts_with("vbscript:") {
        return true;
    }
    if compact.starts_with("data:") {
        return !(compact.starts_with("data:image/") || compact.starts_with("data:font/"));
    }
    false
}

fn sanitize_open_tag(tag_name: &str, attr_slice: &str, self_close: bool) -> String {
    let mut out = String::with_capacity(tag_name.len() + attr_slice.len() + 4);
    out.push('<');
    out.push_str(tag_name);

    let bytes = attr_slice.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let name_start = i;
        while i < bytes.len()
            && !bytes[i].is_ascii_whitespace()
            && bytes[i] != b'='
            && bytes[i] != b'/'
        {
            i += 1;
        }
        let attr_name = attr_slice[name_start..i].trim();
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let mut raw_val: Option<&str> = None;
        let mut val_quoted: Option<&str> = None;
        if i < bytes.len() && bytes[i] == b'=' {
            i += 1;
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if i < bytes.len() && (bytes[i] == b'"' || bytes[i] == b'\'') {
                let q = bytes[i];
                let q_start = i;
                i += 1;
                let v_start = i;
                while i < bytes.len() && bytes[i] != q {
                    i += 1;
                }
                raw_val = Some(&attr_slice[v_start..i]);
                if i < bytes.len() && bytes[i] == q {
                    i += 1;
                }
                val_quoted = Some(&attr_slice[q_start..i]);
            } else {
                let v_start = i;
                while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
                    i += 1;
                }
                raw_val = Some(&attr_slice[v_start..i]);
            }
        }
        if attr_name.is_empty() || attr_name == "/" {
            continue;
        }
        let attr_low = attr_name.to_ascii_lowercase();
        if attr_low.starts_with("on") || attr_low == "srcdoc" {
            continue;
        }
        let is_uri_attr = matches!(
            attr_low.as_str(),
            "href" | "src" | "xlink:href" | "action" | "formaction" | "poster" | "data"
        );
        if is_uri_attr {
            if let Some(v) = raw_val {
                if is_dangerous_uri_val(v) {
                    continue;
                }
            }
        }
        out.push(' ');
        out.push_str(attr_name);
        if let Some(vq) = val_quoted {
            out.push('=');
            out.push_str(vq);
        } else if let Some(v) = raw_val {
            out.push('=');
            out.push('"');
            out.push_str(&escape_html(v));
            out.push('"');
        }
    }
    if self_close {
        out.push_str("/>");
    } else {
        out.push('>');
    }
    out
}

/// Strips active script tags, event handlers (`on*`), `srcdoc`, dangerous URIs, and
/// nested frame/plugin elements from user-uploaded HTML before sandbox serving or download.
pub fn sanitize_uploaded_html(raw: &str) -> String {
    let lower = raw.to_ascii_lowercase();
    let mut out = String::with_capacity(raw.len());
    let mut pos = 0usize;

    while pos < raw.len() {
        let Some(rel) = raw[pos..].find('<') else {
            out.push_str(&raw[pos..]);
            break;
        };
        let lt = pos + rel;
        out.push_str(&raw[pos..lt]);

        if lower[lt..].starts_with("<!--") {
            if let Some(end_rel) = lower[lt + 4..].find("-->") {
                pos = lt + 4 + end_rel + 3;
            } else {
                break;
            }
            continue;
        }

        if lower[lt..].starts_with("<!") || lower[lt..].starts_with("<?") {
            if let Some(gt) = find_tag_close(raw, lt + 2) {
                if lower[lt..].starts_with("<!doctype") {
                    out.push_str(&raw[lt..=gt]);
                }
                pos = gt + 1;
            } else {
                break;
            }
            continue;
        }

        let is_close = raw.as_bytes().get(lt + 1) == Some(&b'/');
        let name_start = lt + if is_close { 2 } else { 1 };
        let mut name_end = name_start;
        let bytes = raw.as_bytes();
        while name_end < bytes.len()
            && (bytes[name_end].is_ascii_alphanumeric()
                || matches!(bytes[name_end], b'-' | b'_' | b':'))
        {
            name_end += 1;
        }
        if name_end == name_start {
            out.push_str("&lt;");
            pos = lt + 1;
            continue;
        }
        let tag_name = &raw[name_start..name_end];
        let tag_low = &lower[name_start..name_end];
        let Some(gt) = find_tag_close(raw, name_end) else {
            break;
        };

        if matches!(
            tag_low,
            "script" | "iframe" | "object" | "applet" | "foreignobject"
        ) {
            if is_close {
                pos = gt + 1;
                continue;
            }
            let close_pat = format!("</{tag_low}");
            if let Some(close_rel) = lower[gt + 1..].find(&close_pat) {
                let close_start = gt + 1 + close_rel;
                if let Some(close_gt) = find_tag_close(raw, close_start + close_pat.len()) {
                    pos = close_gt + 1;
                    continue;
                }
            }
            break;
        }

        if matches!(tag_low, "embed" | "base") {
            pos = gt + 1;
            continue;
        }

        if !is_close && tag_low == "meta" && lower[lt..=gt].contains("refresh") {
            pos = gt + 1;
            continue;
        }

        if is_close {
            out.push_str("</");
            out.push_str(tag_name);
            out.push('>');
            pos = gt + 1;
            continue;
        }

        if tag_low == "style" {
            let mut attr_slice = &raw[name_end..gt];
            let self_close = attr_slice.trim_end().ends_with('/');
            if self_close {
                attr_slice = attr_slice.trim_end().strip_suffix('/').unwrap_or(attr_slice);
            }
            out.push_str(&sanitize_open_tag(tag_name, attr_slice, self_close));
            if !self_close {
                if let Some(end_rel) = lower[gt + 1..].find("</style>") {
                    let css_body = &raw[gt + 1..gt + 1 + end_rel];
                    let css_low = &lower[gt + 1..gt + 1 + end_rel];
                    if css_low.contains("expression(") || css_low.contains("-moz-binding") {
                        out.push_str("/* blocked unsafe css */");
                    } else {
                        out.push_str(css_body);
                    }
                    out.push_str("</style>");
                    pos = gt + 1 + end_rel + "</style>".len();
                    continue;
                }
            }
            pos = gt + 1;
            continue;
        }

        let mut attr_slice = &raw[name_end..gt];
        let self_close = attr_slice.trim_end().ends_with('/');
        if self_close {
            attr_slice = attr_slice.trim_end().strip_suffix('/').unwrap_or(attr_slice);
        }
        out.push_str(&sanitize_open_tag(tag_name, attr_slice, self_close));
        pos = gt + 1;
    }

    out
}

/// Extracts `<head>` styles and a single 1-based `<section class="slide">` slice so
/// `/review/` can switch HTML slides purely server-side without `allow-scripts`.
pub fn render_single_html_slide(sanitized_html: &str, page_no: i32) -> String {
    let ranges = page_ranges_for_html(sanitized_html);
    if page_no < 1 || (page_no as usize) > ranges.len() {
        return sanitized_html.to_string();
    }
    let (start, end) = ranges[(page_no - 1) as usize];
    let lower = sanitized_html.to_ascii_lowercase();
    if let (Some(hs), Some(he)) = (lower.find("<head"), lower.find("</head>")) {
        if he > hs {
            let head_slice = &sanitized_html[hs..he + "</head>".len()];
            return format!(
                "<!DOCTYPE html><html lang=\"ko\">{head_slice}<body>{}</body></html>",
                &sanitized_html[start..end]
            );
        }
    }
    if let (Some(ss), Some(se)) = (lower.find("<style"), lower.find("</style>")) {
        if se > ss {
            return format!(
                "<!DOCTYPE html><html lang=\"ko\"><head><meta charset=\"utf-8\">{}</head><body>{}</body></html>",
                &sanitized_html[ss..se + "</style>".len()],
                &sanitized_html[start..end]
            );
        }
    }
    format!(
        "<!DOCTYPE html><html lang=\"ko\"><head><meta charset=\"utf-8\"></head><body>{}</body></html>",
        &sanitized_html[start..end]
    )
}

fn is_leaf_editable_inner(inner: &str) -> bool {
    // Allow plain text or <br> / <br/> / <br /> line breaks inside leaf nodes;
    // reject arbitrary nested HTML elements so structural tags cannot be corrupted.
    let mut idx = 0usize;
    let bytes = inner.as_bytes();
    while let Some(rel) = inner[idx..].find('<') {
        let pos = idx + rel;
        let rest = &inner[pos..];
        let lower_head: String = rest.chars().take(8).collect::<String>().to_ascii_lowercase();
        if lower_head.starts_with("<br>") {
            idx = pos + 4;
        } else if lower_head.starts_with("<br/>") {
            idx = pos + 5;
        } else if lower_head.starts_with("<br />") {
            idx = pos + 6;
        } else {
            let _ = bytes;
            return false;
        }
    }
    true
}

fn should_skip_chrome_text(tag: &str, text: &str) -> bool {
    let t = text.trim();
    if t.is_empty() {
        return true;
    }
    if tag == "button" && matches!(t, "복사" | "‹" | "›" | "×" | "전체 화면") {
        return true;
    }
    false
}

pub fn extract_html_page_blocks(html: &str, page_no: i32) -> Result<Vec<HtmlBlockItem>, &'static str> {
    let ranges = page_ranges_for_html(html);
    if page_no < 1 || (page_no as usize) > ranges.len() {
        return Err("페이지를 찾을 수 없습니다");
    }
    let (p_start, p_end) = ranges[(page_no - 1) as usize];
    let lower = html.to_ascii_lowercase();
    let editable_tags = [
        "h1", "h2", "h3", "p", "li", "dt", "dd", "th", "td", "pre", "button", "span", "strong",
        "small", "b", "em",
    ];

    let mut blocks = Vec::new();
    let mut pos = p_start;
    let mut seq = 0usize;

    while pos < p_end {
        let Some(rel) = html[pos..p_end].find('<') else {
            break;
        };
        let tag_start = pos + rel;
        if html[tag_start..].starts_with("<!--") {
            if let Some(cend) = html[tag_start + 4..p_end].find("-->") {
                pos = tag_start + 4 + cend + 3;
                continue;
            }
            break;
        }

        // Skip script/style/svg subtrees completely
        let mut skipped_opaque = false;
        for opaque in ["script", "style", "svg"] {
            let pat = format!("<{opaque}");
            if lower[tag_start..p_end].starts_with(&pat) {
                let next_b = lower.as_bytes().get(tag_start + pat.len()).copied();
                if matches!(next_b, Some(b' ' | b'\t' | b'\r' | b'\n' | b'>')) {
                    let close_pat = format!("</{opaque}>");
                    if let Some(cend) = lower[tag_start..p_end].find(&close_pat) {
                        pos = tag_start + cend + close_pat.len();
                    } else {
                        pos = p_end;
                    }
                    skipped_opaque = true;
                    break;
                }
            }
        }
        if skipped_opaque {
            continue;
        }

        let mut matched_tag = None;
        for tag in editable_tags {
            let pat = format!("<{tag}");
            if lower[tag_start..p_end].starts_with(&pat) {
                let next_b = lower.as_bytes().get(tag_start + pat.len()).copied();
                if matches!(next_b, Some(b' ' | b'\t' | b'\r' | b'\n' | b'>')) {
                    matched_tag = Some(tag);
                    break;
                }
            }
        }

        let Some(tag) = matched_tag else {
            pos = tag_start + 1;
            continue;
        };
        let Some(open_gt) = find_tag_close(html, tag_start + 1 + tag.len()) else {
            break;
        };
        if open_gt >= p_end {
            break;
        }
        let inner_start = open_gt + 1;
        let close_pat = format!("</{tag}>");
        let Some(close_rel) = lower[inner_start..p_end].find(&close_pat) else {
            pos = inner_start;
            continue;
        };
        let inner_end = inner_start + close_rel;
        let inner = &html[inner_start..inner_end];

        if is_leaf_editable_inner(inner) {
            let readable = if tag == "pre" {
                decode_basic_entities(inner)
            } else {
                strip_tags_clean(inner)
            };
            if !should_skip_chrome_text(tag, &readable) {
                seq += 1;
                blocks.push(HtmlBlockItem {
                    block_id: format!("p{page_no}-b{seq}"),
                    tag: tag.to_string(),
                    text: readable,
                    inner_start,
                    inner_end,
                });
            }
            pos = inner_end + close_pat.len();
        } else {
            pos = inner_start;
        }
    }

    Ok(blocks)
}

pub fn apply_html_block_edits(
    html_src: &str,
    page_no: i32,
    edits: &[HtmlBlockPatchInput],
) -> Result<(String, Vec<HtmlBlockDiff>, Option<String>), &'static str> {
    if edits.is_empty() || edits.len() > 200 {
        return Err("수정할 문구 목록이 비어 있거나 너무 많습니다");
    }
    let blocks = extract_html_page_blocks(html_src, page_no)?;
    let block_map: HashMap<&str, &HtmlBlockItem> =
        blocks.iter().map(|b| (b.block_id.as_str(), b)).collect();

    struct PendingPatch {
        start: usize,
        end: usize,
        replacement: String,
    }

    let mut seen_ids = HashSet::new();
    let mut pending = Vec::new();
    let mut diffs = Vec::new();

    for ed in edits {
        if !seen_ids.insert(ed.block_id.as_str()) {
            return Err("중복된 블록 ID가 있습니다");
        }
        let Some(blk) = block_map.get(ed.block_id.as_str()) else {
            return Err("존재하지 않는 문구 블록 ID입니다");
        };
        if ed.new_text.contains('\0') || ed.new_text.chars().count() > 20_000 {
            return Err("문구 길이가 허용 범위를 초과했습니다");
        }
        let cleaned = ed.new_text.replace("\r\n", "\n").replace('\r', "\n");
        if cleaned == blk.text {
            continue;
        }
        let escaped = escape_html(&cleaned);
        let replacement = if blk.tag == "pre" {
            escaped
        } else {
            escaped.replace('\n', "<br>")
        };
        diffs.push(HtmlBlockDiff {
            block_id: blk.block_id.clone(),
            tag: blk.tag.clone(),
            old_text: blk.text.clone(),
            new_text: cleaned,
        });
        pending.push(PendingPatch {
            start: blk.inner_start,
            end: blk.inner_end,
            replacement,
        });
    }

    if pending.is_empty() {
        return Err("변경된 내용이 없습니다");
    }

    pending.sort_by(|a, b| b.start.cmp(&a.start));
    for pair in pending.windows(2) {
        if pair[0].start < pair[1].end {
            return Err("겹치는 문구 영역은 동시에 수정할 수 없습니다");
        }
    }

    let mut out = html_src.to_string();
    for patch in pending {
        out.replace_range(patch.start..patch.end, &patch.replacement);
    }

    let updated_pages = extract_html_pages(&out);
    let new_title = updated_pages
        .into_iter()
        .find(|p| p.page_no == page_no)
        .map(|p| p.title);

    Ok((out, diffs, new_title))
}

fn parse_slide_num_from_zip_name(name: &str) -> Option<usize> {
    let rest = name.strip_prefix("ppt/slides/slide")?;
    let num_str = rest.strip_suffix(".xml")?;
    num_str.parse::<usize>().ok()
}

fn extract_drawingml_lines(xml: &str) -> Vec<String> {
    let mut paragraphs = Vec::new();
    let mut cur_para = String::new();
    let mut pos = 0usize;

    while pos < xml.len() {
        if let Some(rel) = xml[pos..].find('<') {
            let start = pos + rel;
            if xml[start..].starts_with("<a:t") {
                if let Some(gt) = find_tag_close(xml, start + 4) {
                    if !xml[start..=gt].ends_with("/>") {
                        if let Some(end_rel) = xml[gt + 1..].find("</a:t>") {
                            cur_para.push_str(&decode_basic_entities(&xml[gt + 1..gt + 1 + end_rel]));
                            pos = gt + 1 + end_rel + 6;
                            continue;
                        }
                    }
                }
            } else if xml[start..].starts_with("</a:p>") {
                let t = cur_para.trim();
                if !t.is_empty() {
                    paragraphs.push(t.to_string());
                }
                cur_para.clear();
                pos = start + 6;
                continue;
            }
            pos = start + 1;
        } else {
            break;
        }
    }
    let tail = cur_para.trim();
    if !tail.is_empty() {
        paragraphs.push(tail.to_string());
    }
    paragraphs
}

pub fn extract_pptx_pages(bytes: &[u8]) -> Result<Vec<ExtractedPage>, &'static str> {
    let cur = std::io::Cursor::new(bytes);
    let mut archive = zip::ZipArchive::new(cur).map_err(|_| "PPTX 파일을 열 수 없습니다")?;
    let mut slide_entries: Vec<(usize, String)> = Vec::new();
    for i in 0..archive.len() {
        let file = archive.by_index(i).map_err(|_| "PPTX 슬라이드를 읽을 수 없습니다")?;
        if let Some(n) = parse_slide_num_from_zip_name(file.name()) {
            slide_entries.push((n, file.name().to_string()));
        }
    }
    slide_entries.sort_by_key(|(n, _)| *n);
    slide_entries.truncate(MAX_REVIEW_PAGES);

    let mut pages = Vec::with_capacity(slide_entries.len());
    for (idx, (_orig_num, entry_name)) in slide_entries.iter().enumerate() {
        let page_no = (idx + 1) as i32;
        let mut f = archive.by_name(entry_name).map_err(|_| "PPTX 슬라이드를 읽을 수 없습니다")?;
        let mut xml = String::new();
        f.by_ref().take(4 * 1024 * 1024).read_to_string(&mut xml).map_err(|_| "PPTX 인코딩 오류")?;
        let lines = extract_drawingml_lines(&xml);
        let title = lines
            .first()
            .map(|s| s.chars().take(160).collect())
            .unwrap_or_else(|| format!("슬라이드 {page_no}"));
        pages.push(ExtractedPage {
            page_no,
            label: format!("슬라이드 {page_no}"),
            title,
            width: 1360,
            height: 765,
            image_rel_path: None,
            meta: json!({
                "kind": "pptx_text",
                "lines": lines.into_iter().take(40).collect::<Vec<_>>(),
            }),
        });
    }

    if pages.is_empty() {
        pages.push(ExtractedPage {
            page_no: 1,
            label: "슬라이드 1".to_string(),
            title: "슬라이드 1".to_string(),
            width: 1360,
            height: 765,
            image_rel_path: None,
            meta: json!({ "kind": "pptx_text", "lines": [] }),
        });
    }
    Ok(pages)
}

fn find_program(candidates: &[&'static str]) -> Option<&'static str> {
    for &c in candidates {
        if Command::new(c)
            .arg("--version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok()
        {
            return Some(c);
        }
    }
    None
}

fn wait_with_timeout(mut child: std::process::Child, timeout: Duration) -> Result<bool, String> {
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(st)) => return Ok(st.success()),
            Ok(None) => {
                if start.elapsed() >= timeout {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err("timeout".to_string());
                }
                std::thread::sleep(Duration::from_millis(80));
            }
            Err(e) => return Err(e.to_string()),
        }
    }
}

fn parse_png_dimensions(bytes: &[u8]) -> Option<(i32, i32)> {
    if bytes.len() >= 24 && &bytes[0..8] == b"\x89PNG\r\n\x1a\n" && &bytes[12..16] == b"IHDR" {
        let w = i32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
        let h = i32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
        if (64..=8000).contains(&w) && (64..=8000).contains(&h) {
            return Some((w, h));
        }
    }
    None
}

fn collect_rendered_pngs(
    pages_dir: &Path,
    rel_prefix: &str,
    existing_pages: Option<&[ExtractedPage]>,
) -> Vec<ExtractedPage> {
    let mut files: Vec<PathBuf> = fs::read_dir(pages_dir)
        .ok()
        .into_iter()
        .flatten()
        .filter_map(|e| e.ok().map(|x| x.path()))
        .filter(|p| {
            p.extension()
                .and_then(|s| s.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("png"))
        })
        .collect();
    files.sort();
    files.truncate(MAX_REVIEW_PAGES);

    let mut pages = Vec::with_capacity(files.len());
    for (idx, p) in files.into_iter().enumerate() {
        let page_no = (idx + 1) as i32;
        let canonical_name = format!("p{page_no:03}.png");
        let canonical_path = pages_dir.join(&canonical_name);
        if p != canonical_path {
            let _ = fs::rename(&p, &canonical_path);
        }
        let dims = fs::read(&canonical_path)
            .ok()
            .and_then(|b| parse_png_dimensions(&b))
            .unwrap_or((1360, 765));
        let prev = existing_pages.and_then(|arr| arr.get(idx));
        pages.push(ExtractedPage {
            page_no,
            label: prev
                .map(|x| x.label.clone())
                .unwrap_or_else(|| format!("페이지 {page_no}")),
            title: prev
                .map(|x| x.title.clone())
                .unwrap_or_else(|| format!("페이지 {page_no}")),
            width: dims.0,
            height: dims.1,
            image_rel_path: Some(format!("{rel_prefix}/pages/{canonical_name}")),
            meta: prev
                .map(|x| x.meta.clone())
                .unwrap_or_else(|| json!({ "kind": "rendered_png" })),
        });
    }
    pages
}

fn render_pdf_to_png_pages(
    pdf_path: &Path,
    pages_dir: &Path,
    rel_prefix: &str,
    existing_pages: Option<&[ExtractedPage]>,
) -> Result<Vec<ExtractedPage>, &'static str> {
    let Some(pdftoppm) = find_program(&["pdftoppm"]) else {
        return Err("pdftoppm_missing");
    };
    fs::create_dir_all(pages_dir).map_err(|_| "io_error")?;
    let prefix = pages_dir.join("page");
    let child = Command::new(pdftoppm)
        .arg("-png")
        .arg("-r")
        .arg("150")
        .arg("-l")
        .arg("120")
        .arg(pdf_path)
        .arg(&prefix)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| "spawn_failed")?;
    let ok = wait_with_timeout(child, Duration::from_secs(60)).map_err(|_| "render_timeout")?;
    if !ok {
        return Err("render_failed");
    }
    let pages = collect_rendered_pngs(pages_dir, rel_prefix, existing_pages);
    if pages.is_empty() {
        return Err("no_pages_rendered");
    }
    Ok(pages)
}

/// Processes uploaded bytes synchronously/blocking: saves source file cleanly
/// under `STORAGE_DIR/review/{doc_uuid}/v{ver}/source.{ext}`, extracts page
/// metadata, and attempts headless PDF/PPT->PNG rendering when tools exist.
pub fn prepare_review_version_files(
    storage_dir: &Path,
    doc_public_id: Uuid,
    version_no: i32,
    validated: &ValidatedReviewUpload,
    bytes: &[u8],
) -> Result<(String, String, String, Vec<ExtractedPage>), &'static str> {
    let rel_prefix = format!("{doc_public_id}/v{version_no}");
    let rel_source = format!("{rel_prefix}/source.{}", validated.ext);
    let abs_source = safe_review_resolve(storage_dir, &rel_source)?;
    let abs_pages_dir = safe_review_resolve(storage_dir, &format!("{rel_prefix}/pages"))?;

    atomic_write_review_file(&abs_source, bytes).map_err(|_| "파일 저장에 실패했습니다")?;

    match validated.file_kind {
        "html" => {
            let sliced = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
            let txt = std::str::from_utf8(sliced).map_err(|_| "HTML 인코딩 오류")?;
            let pages = extract_html_pages(txt);
            Ok((
                rel_source,
                "ready".to_string(),
                "HTML 슬라이드를 샌드박스 프레임에서 직접 표시하고 문구를 수정할 수 있습니다."
                    .to_string(),
                pages,
            ))
        }
        "image" => {
            let rel_page = format!("{rel_prefix}/pages/p001.{}", validated.ext);
            let abs_page = safe_review_resolve(storage_dir, &rel_page)?;
            atomic_write_review_file(&abs_page, bytes)
                .map_err(|_| "이미지 페이지 저장에 실패했습니다")?;
            let (w, h) = parse_png_dimensions(bytes).unwrap_or((1360, 765));
            let pages = vec![ExtractedPage {
                page_no: 1,
                label: "이미지 1".to_string(),
                title: validated.original_name.clone(),
                width: w,
                height: h,
                image_rel_path: Some(rel_page),
                meta: json!({ "kind": "image" }),
            }];
            Ok((rel_source, "ready".to_string(), String::new(), pages))
        }
        "pdf" => match render_pdf_to_png_pages(&abs_source, &abs_pages_dir, &rel_prefix, None) {
            Ok(pages) => Ok((rel_source, "ready".to_string(), String::new(), pages)),
            Err(_) => {
                let fallback = vec![ExtractedPage {
                    page_no: 1,
                    label: "PDF".to_string(),
                    title: validated.original_name.clone(),
                    width: 1360,
                    height: 765,
                    image_rel_path: None,
                    meta: json!({ "kind": "pdf_embed" }),
                }];
                Ok((
                    rel_source,
                    "partial".to_string(),
                    "서버에 pdftoppm 이 설치되지 않아 브라우저 PDF 미리보기 위에 주석을 표시합니다."
                        .to_string(),
                    fallback,
                ))
            }
        },
        "pptx" | "ppt" => {
            let parsed_slides = if validated.file_kind == "pptx" {
                extract_pptx_pages(bytes).unwrap_or_default()
            } else {
                vec![ExtractedPage {
                    page_no: 1,
                    label: "슬라이드 1".to_string(),
                    title: validated.original_name.clone(),
                    width: 1360,
                    height: 765,
                    image_rel_path: None,
                    meta: json!({ "kind": "ppt_legacy" }),
                }]
            };

            if let Some(soffice) = find_program(&["soffice", "libreoffice"]) {
                let tmp_dir = abs_pages_dir.with_file_name(format!("lo-tmp-{}", Uuid::new_v4()));
                let profile_dir = tmp_dir.join("profile");
                let _ = fs::create_dir_all(&profile_dir);
                let user_inst = format!("-env:UserInstallation=file://{}", profile_dir.display());
                let lo_res = Command::new(soffice)
                    .arg("--headless")
                    .arg("--nologo")
                    .arg("--nofirststartwizard")
                    .arg("--norestore")
                    .arg(&user_inst)
                    .arg("--convert-to")
                    .arg("pdf")
                    .arg("--outdir")
                    .arg(&tmp_dir)
                    .arg(&abs_source)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()
                    .ok()
                    .and_then(|c| wait_with_timeout(c, Duration::from_secs(120)).ok())
                    .unwrap_or(false);

                if lo_res {
                    let pdf_path = tmp_dir.join("source.pdf");
                    if pdf_path.is_file() {
                        if let Ok(rendered) = render_pdf_to_png_pages(
                            &pdf_path,
                            &abs_pages_dir,
                            &rel_prefix,
                            Some(&parsed_slides),
                        ) {
                            let _ = fs::remove_dir_all(&tmp_dir);
                            return Ok((rel_source, "ready".to_string(), String::new(), rendered));
                        }
                    }
                }
                let _ = fs::remove_dir_all(&tmp_dir);
            }

            Ok((
                rel_source,
                "partial".to_string(),
                "서버에 LibreOffice/pdftoppm 이 없어 슬라이드 텍스트 카드 모드로 열립니다 (원본 다운로드·Excalidraw 피드백·새 버전 업로드는 정상 동작)."
                    .to_string(),
                parsed_slides,
            ))
        }
        _ => Err("지원하지 않는 파일 형식입니다"),
    }
}

fn is_valid_color_str(s: &str) -> bool {
    if s == "transparent" {
        return true;
    }
    if let Some(hex) = s.strip_prefix('#') {
        return matches!(hex.len(), 3 | 4 | 6 | 8) && hex.bytes().all(|b| b.is_ascii_hexdigit());
    }
    false
}

pub fn sanitize_review_element(raw: &Value) -> Result<SanitizedReviewElement, &'static str> {
    let obj = raw.as_object().ok_or("bad_element")?;
    let id = obj
        .get("id")
        .and_then(Value::as_str)
        .ok_or("bad_id")?
        .trim();
    if id.is_empty()
        || id.len() > 64
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    {
        return Err("bad_id");
    }

    let el_type = obj.get("type").and_then(Value::as_str).ok_or("bad_type")?;
    if !ALLOWED_ELEMENT_TYPES.contains(&el_type) {
        return Err("bad_type");
    }

    let mut filtered = Map::new();
    for key in ALLOWED_ELEMENT_KEYS {
        if let Some(val) = obj.get(*key) {
            filtered.insert((*key).to_string(), val.clone());
        }
    }

    for key in [
        "x",
        "y",
        "width",
        "height",
        "angle",
        "strokeWidth",
        "roughness",
        "opacity",
        "seed",
    ] {
        let f = filtered
            .get(key)
            .and_then(Value::as_f64)
            .ok_or("bad_geometry")?;
        if !f.is_finite() || f.abs() > 1.0e7 {
            return Err("bad_geometry");
        }
        if matches!(key, "width" | "height" | "strokeWidth" | "opacity") && f < 0.0 {
            return Err("bad_geometry");
        }
    }
    if filtered["opacity"].as_f64().unwrap_or(0.0) > 100.0 {
        return Err("bad_geometry");
    }

    let version = filtered
        .get("version")
        .and_then(Value::as_i64)
        .ok_or("bad_version")?;
    let version_nonce = filtered
        .get("versionNonce")
        .and_then(Value::as_i64)
        .ok_or("bad_version")?;
    let is_deleted = filtered
        .get("isDeleted")
        .and_then(Value::as_bool)
        .ok_or("bad_version")?;
    if !(1..=2_147_483_646).contains(&version)
        || !(0..=4_294_967_295).contains(&version_nonce)
        || filtered.get("locked").and_then(Value::as_bool).is_none()
    {
        return Err("bad_version");
    }

    for key in ["strokeColor", "backgroundColor"] {
        let col = filtered
            .get(key)
            .and_then(Value::as_str)
            .ok_or("bad_color")?;
        if !is_valid_color_str(col) {
            return Err("bad_color");
        }
    }

    for key in ["text", "originalText", "name"] {
        if let Some(val) = filtered.get(key) {
            if !val.is_null() {
                let s = val.as_str().ok_or("bad_text")?;
                if s.len() > 32_000 || s.contains('\0') {
                    return Err("bad_text");
                }
            }
        }
    }

    if let Some(link_val) = filtered.get("link") {
        if !link_val.is_null() {
            let s = link_val.as_str().ok_or("bad_link")?;
            if s.len() > 2000 || (!s.starts_with("https://") && !s.starts_with('/')) {
                return Err("bad_link");
            }
        }
    }

    for key in ["groupIds", "boundElements", "points", "pressures", "fixedSegments"] {
        if let Some(val) = filtered.get(key) {
            if !val.is_null() {
                let arr = val.as_array().ok_or("bad_points")?;
                if arr.len() > 5000 {
                    return Err("bad_points");
                }
            }
        }
    }

    let data = Value::Object(filtered);
    let serialized = serde_json::to_string(&data).map_err(|_| "bad_element")?;
    if serialized.len() > MAX_ELEMENT_JSON_BYTES {
        return Err("element_too_large");
    }

    Ok(SanitizedReviewElement {
        element_id: id.to_string(),
        el_type: el_type.to_string(),
        version: version as i32,
        version_nonce,
        is_deleted,
        data,
    })
}

pub fn sanitize_review_elements_batch(
    raw: &[Value],
) -> Result<Vec<SanitizedReviewElement>, &'static str> {
    if raw.len() > MAX_BATCH_ELEMENTS {
        return Err("한 번에 최대 500개의 요소만 저장할 수 있습니다");
    }
    let mut out = Vec::with_capacity(raw.len());
    for item in raw {
        out.push(sanitize_review_element(item)?);
    }
    Ok(out)
}

fn status_ko(st: &str) -> &'static str {
    match st {
        "skip" => "스킵 (문제없음)",
        "feedback" => "피드백 있음",
        "changes_requested" => "수정 요청",
        "approved" => "승인",
        _ => "미검토",
    }
}

pub fn build_review_report_outputs(
    doc: &ReviewDocRow,
    ver: &ReviewVersionRow,
    pages: &[ReviewPageRow],
    comments: &[ReviewVersionCommentRow],
    edit_logs: &[ReviewEditLogRow],
) -> (String, String) {
    let mut comments_by_page: HashMap<i32, Vec<&ReviewVersionCommentRow>> = HashMap::new();
    for c in comments {
        comments_by_page.entry(c.page_no).or_default().push(c);
    }

    let included: Vec<&ReviewPageRow> = pages
        .iter()
        .filter(|p| {
            if p.review_status == "skip" {
                return false;
            }
            let cmts = comments_by_page.get(&p.page_no).map(Vec::len).unwrap_or(0);
            p.element_count > 0
                || cmts > 0
                || matches!(
                    p.review_status.as_str(),
                    "feedback" | "changes_requested" | "approved"
                )
        })
        .collect();

    let mut md = String::new();
    let _ = writeln!(md, "# 문서 리뷰 리포트 — {} (v{})", doc.title, ver.version_no);
    let _ = writeln!(md);
    let _ = writeln!(md, "- **원본 파일**: `{}` ({})", ver.original_name, ver.file_kind);
    let _ = writeln!(
        md,
        "- **요약**: 전체 {}페이지 중 **포함 {}페이지** (스킵/미검토 {}페이지 제외)",
        pages.len(),
        included.len(),
        pages.len().saturating_sub(included.len())
    );
    let _ = writeln!(md);

    if !doc.description.trim().is_empty() {
        let _ = writeln!(md, "> {}", doc.description.trim());
        let _ = writeln!(md);
    }

    if included.is_empty() {
        let _ = writeln!(md, "_아직 피드백이 남긴 페이지가 없습니다._");
    } else {
        for p in &included {
            let _ = writeln!(md, "## p.{} — {} (`{}`)", p.page_no, p.title, p.label);
            let _ = writeln!(md, "- **상태**: {}", status_ko(&p.review_status));
            if let Some(tags) = p.tags.as_array() {
                let ts: Vec<&str> = tags.iter().filter_map(Value::as_str).collect();
                if !ts.is_empty() {
                    let _ = writeln!(md, "- **태그**: {}", ts.join(" "));
                }
            }
            if p.element_count > 0 {
                let _ = writeln!(md, "- **Excalidraw 주석**: {}개", p.element_count);
            }
            if let Some(cmts) = comments_by_page.get(&p.page_no) {
                for c in cmts {
                    let resolved = if c.resolved_at.is_some() { " [해결]" } else { "" };
                    let _ = writeln!(md, "- **{}**{}: {}", c.author_name, resolved, c.body);
                }
            }
            let _ = writeln!(md);
        }
    }

    if !edit_logs.is_empty() {
        let _ = writeln!(md, "## HTML 문구 직접 수정 이력");
        let _ = writeln!(md);
        for lg in edit_logs.iter().take(20) {
            let _ = writeln!(
                md,
                "- v{} → v{} · p.{} · {} : {}",
                lg.from_version, lg.to_version, lg.page_no, lg.actor_name, lg.summary
            );
        }
    }

    let mut cards_html = String::new();
    for p in &included {
        let mut tags_html = String::new();
        if let Some(tags) = p.tags.as_array() {
            for t in tags.iter().filter_map(Value::as_str) {
                let _ = write!(tags_html, r#"<span class="tag">{}</span>"#, escape_html(t));
            }
        }
        let mut cmts_html = String::new();
        if let Some(cmts) = comments_by_page.get(&p.page_no) {
            for c in cmts {
                let res_badge = if c.resolved_at.is_some() {
                    r#"<span class="res">해결됨</span>"#
                } else {
                    ""
                };
                let _ = write!(
                    cmts_html,
                    r#"<div class="cmt"><div class="cmt-head"><strong>{}</strong>{res_badge}</div><p>{}</p></div>"#,
                    escape_html(&c.author_name),
                    escape_html(&c.body)
                );
            }
        } else {
            cmts_html.push_str(r#"<p class="muted">텍스트 코멘트 없음</p>"#);
        }

        let _ = write!(
            cards_html,
            r##"<article class="card">
  <header class="card-head">
    <span class="pno">p.{}</span>
    <h2>{}</h2>
    <span class="pill">{}</span>
    <span class="pill st">{}</span>
    <span class="pill">주석 {}개</span>
    {tags_html}
  </header>
  <div class="card-body">{cmts_html}</div>
</article>"##,
            p.page_no,
            escape_html(&p.title),
            escape_html(&p.label),
            escape_html(status_ko(&p.review_status)),
            p.element_count
        );
    }

    let report_html = format!(
        r##"<!DOCTYPE html>
<html lang="ko">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>문서 리뷰 리포트 — {} (v{})</title>
<style>
  body {{ margin:0; padding:28px 20px 60px; background:#f4f7f6; color:#0f2a2d; font-family:"Malgun Gothic",sans-serif; line-height:1.55; }}
  main {{ max-width:980px; margin:0 auto; display:flex; flex-direction:column; gap:16px; }}
  .hero, .card {{ background:#fff; border:1px solid #d5e0dc; border-radius:12px; padding:18px 22px; }}
  .hero h1 {{ margin:0 0 8px; font-size:22px; }}
  .meta {{ color:#5a6e70; font-size:14px; }}
  .card-head {{ display:flex; flex-wrap:wrap; align-items:center; gap:8px; border-bottom:1px solid #e4ece9; padding-bottom:10px; margin-bottom:12px; }}
  .pno {{ font-weight:800; color:#087568; }}
  .card-head h2 {{ margin:0; font-size:17px; flex:1 1 220px; }}
  .pill, .tag {{ font-size:12px; padding:2px 8px; border-radius:99px; background:#eef3f1; font-weight:700; }}
  .pill.st {{ background:#dcf2ee; color:#087568; }}
  .tag {{ background:#e6e9fc; color:#3948b5; }}
  .cmt {{ background:#f8fbfa; border-left:4px solid #0c9a8b; padding:10px 14px; border-radius:0 8px 8px 0; margin-bottom:8px; }}
  .cmt-head {{ display:flex; gap:8px; align-items:center; margin-bottom:4px; }}
  .cmt p {{ margin:0; white-space:pre-wrap; }}
  .res {{ font-size:11px; background:#dcf2ee; color:#087568; padding:1px 6px; border-radius:99px; }}
  .muted {{ color:#5a6e70; }}
</style>
</head>
<body>
<main>
  <section class="hero">
    <h1>문서 리뷰 리포트 — {} (v{})</h1>
    <p class="meta">파일: {} · 전체 {}페이지 중 포함 {}페이지</p>
  </section>
  {}
</main>
</body>
</html>"##,
        escape_html(&doc.title),
        ver.version_no,
        escape_html(&doc.title),
        ver.version_no,
        escape_html(&ver.original_name),
        pages.len(),
        included.len(),
        if cards_html.is_empty() {
            r#"<p class="muted">피드백이 남긴 페이지가 없습니다.</p>"#.to_string()
        } else {
            cards_html
        }
    );

    (md, report_html)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn validates_magic_and_rejects_bad_extensions() {
        assert!(sanitize_review_filename("deck.html").is_ok());
        assert!(sanitize_review_filename("deck.php.pdf").is_err());
        assert!(validate_review_upload("x.pdf", b"%PDF-1.7\nhello").is_ok());
        assert!(validate_review_upload("x.pdf", b"NOTPDF").is_err());
        assert!(validate_review_upload("xss.pdf", b"%PDF-1.7 /JavaScript (alert(1))").is_err());
        assert!(validate_review_upload("ok.html", b"<!doctype html><h1>Hi</h1>").is_ok());
        assert!(validate_review_upload("bad.html", b"plain text only").is_err());
    }

    #[test]
    fn extracts_html_slides_and_edits_text_safely_preserving_scripts() {
        let sample = r#"<!DOCTYPE html>
<html>
<head><style>.slide{color:#000}</style></head>
<body>
<section class="slide" data-part="0"><div class="stage" data-label="시작">
  <h1 class="a">원래 제목<br>둘째 줄</h1>
  <p class="lead">설명 문장입니다.</p>
  <div data-flip><button class="flip"><b>카드</b></button></div>
</div></section>
<section class="slide" data-part="1"><div class="stage" data-label="실습">
  <h2>두 번째 장</h2>
  <p>구매실 예시 문구</p>
</div></section>
<script>const x = 1 + 2;</script>
</body>
</html>"#;

        let pages = extract_html_pages(sample);
        assert_eq!(pages.len(), 2);
        assert_eq!(pages[0].title, "원래 제목\n둘째 줄");
        assert_eq!(pages[0].label, "시작");
        assert_eq!(pages[1].title, "두 번째 장");

        let blocks = extract_html_page_blocks(sample, 1).unwrap();
        let lead = blocks.iter().find(|b| b.text == "설명 문장입니다.").unwrap();

        let (updated, diffs, new_title) = apply_html_block_edits(
            sample,
            1,
            &[HtmlBlockPatchInput {
                block_id: lead.block_id.clone(),
                new_text: "수정된 설명 <script>eval('bad')</script>".to_string(),
            }],
        )
        .unwrap();

        assert_eq!(diffs.len(), 1);
        assert!(new_title.is_some());
        assert!(updated.contains("&lt;script&gt;eval(&#39;bad&#39;)&lt;/script&gt;"));
        assert!(!updated.contains("<script>eval('bad')</script>"));
        assert!(updated.contains("<script>const x = 1 + 2;</script>"));
        assert!(updated.contains(".slide{color:#000}"));
    }

    #[test]
    fn extracts_pptx_slides_from_zip_xml() {
        let mut buf = Vec::new();
        {
            let mut zw = zip::ZipWriter::new(std::io::Cursor::new(&mut buf));
            let opts = zip::write::SimpleFileOptions::default();
            zw.start_file("ppt/presentation.xml", opts).unwrap();
            zw.write_all(b"<p:presentation/>").unwrap();
            zw.start_file("ppt/slides/slide1.xml", opts).unwrap();
            zw.write_all("<p:sld><a:p><a:r><a:t>첫 슬라이드 제목</a:t></a:r></a:p><a:p><a:r><a:t>본문 항목</a:t></a:r></a:p></p:sld>".as_bytes()).unwrap();
            zw.start_file("ppt/slides/slide2.xml", opts).unwrap();
            zw.write_all("<p:sld><a:p><a:r><a:t>둘째 슬라이드</a:t></a:r></a:p></p:sld>".as_bytes()).unwrap();
            zw.finish().unwrap();
        }
        assert!(validate_review_upload("deck.pptx", &buf).is_ok());
        let pages = extract_pptx_pages(&buf).unwrap();
        assert_eq!(pages.len(), 2);
        assert_eq!(pages[0].title, "첫 슬라이드 제목");
        assert_eq!(pages[1].title, "둘째 슬라이드");
    }

    #[test]
    fn sanitizes_excalidraw_elements_and_rejects_bad_types() {
        let good = json!({
            "id": "rect_1",
            "type": "rectangle",
            "x": 100.0,
            "y": 50.0,
            "width": 200.0,
            "height": 80.0,
            "angle": 0.0,
            "strokeColor": "#0c9a8b",
            "backgroundColor": "transparent",
            "strokeWidth": 2.0,
            "roughness": 1.0,
            "opacity": 100.0,
            "seed": 12345,
            "version": 1,
            "versionNonce": 999,
            "isDeleted": false,
            "locked": false
        });
        assert!(sanitize_review_element(&good).is_ok());

        let mut bad_type = good.clone();
        bad_type["type"] = json!("embeddable");
        assert!(sanitize_review_element(&bad_type).is_err());

        let mut bad_col = good;
        bad_col["strokeColor"] = json!("javascript:alert(1)");
        assert!(sanitize_review_element(&bad_col).is_err());
    }

    #[test]
    fn sanitizes_uploaded_html_and_slices_single_slide() {
        let dirty = r#"<!doctype html><html><head><style>.slide{color:#111}</style></head><body><script>window.__xss=1</script><iframe src="https://evil.test"></iframe><section class="slide" data-label="S1"><h1 onclick="alert(1)">Slide 1</h1><a href="javascript:alert(2)">bad</a><img src=x onerror=alert(3)></section><section class="slide" data-label="S2"><h2>Slide 2</h2></section></body></html>"#;
        let clean = sanitize_uploaded_html(dirty);
        assert!(!clean.to_ascii_lowercase().contains("<script"));
        assert!(!clean.to_ascii_lowercase().contains("<iframe"));
        assert!(!clean.to_ascii_lowercase().contains("onclick"));
        assert!(!clean.to_ascii_lowercase().contains("onerror"));
        assert!(!clean.to_ascii_lowercase().contains("javascript:"));
        assert!(clean.contains(".slide{color:#111}"));
        assert!(clean.contains("Slide 1"));
        assert!(clean.contains("Slide 2"));

        let s2 = render_single_html_slide(&clean, 2);
        assert!(s2.contains(".slide{color:#111}"));
        assert!(s2.contains("Slide 2"));
        assert!(!s2.contains("Slide 1"));
    }

    #[test]
    fn rejects_pptx_with_vba_macro_or_external_file_rels() {
        let mut macro_zip = Vec::new();
        {
            let mut zw = zip::ZipWriter::new(std::io::Cursor::new(&mut macro_zip));
            let opts = zip::write::SimpleFileOptions::default();
            zw.start_file("ppt/presentation.xml", opts).unwrap();
            zw.write_all(b"<p:presentation/>").unwrap();
            zw.start_file("ppt/vbaProject.bin", opts).unwrap();
            zw.write_all(b"VBA_MACRO").unwrap();
            zw.finish().unwrap();
        }
        assert!(validate_review_upload("macro.pptx", &macro_zip).is_err());

        let mut ext_rels_zip = Vec::new();
        {
            let mut zw = zip::ZipWriter::new(std::io::Cursor::new(&mut ext_rels_zip));
            let opts = zip::write::SimpleFileOptions::default();
            zw.start_file("ppt/presentation.xml", opts).unwrap();
            zw.write_all(b"<p:presentation/>").unwrap();
            zw.start_file("ppt/_rels/presentation.xml.rels", opts).unwrap();
            zw.write_all(b"<Relationships><Relationship Id=\"r1\" TargetMode=\"External\" Target=\"file://attacker/share\"/></Relationships>").unwrap();
            zw.finish().unwrap();
        }
        assert!(validate_review_upload("link.pptx", &ext_rels_zip).is_err());
    }
}

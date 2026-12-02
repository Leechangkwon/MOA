use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;

use axum::extract::{Extension, Path as AxumPath, Query, State};
use axum::http::header::{
    HeaderMap, HeaderValue, CACHE_CONTROL, CONTENT_SECURITY_POLICY, REFERRER_POLICY,
    X_CONTENT_TYPE_OPTIONS, X_FRAME_OPTIONS,
};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use chrono::{Datelike, FixedOffset, TimeZone, Utc};
use serde_json::{json, Value};
use uuid::Uuid;

use moa_core::authz::{can_community_write, PermissionSpec};
use moa_core::RequestContext;
use moa_db::auth::SessionUser;
use moa_web::assets::asset_url;
use moa_web::html::{escape_html, DesignPrefs};
use moa_web::shell::{
    render_moa_usage_guide, render_module_shell, ModuleShellExtra, ShellModule, ShellOptions,
    ShellProjectItem,
};

use crate::context::{
    audit_community, no_store_html, parse_design_prefs, parse_uuid_str, require_community,
    sidebar_collapsed, to_page_user, CommunityState,
};
use crate::shared_sql::{
    community_attachment_titles, community_authz, community_embed_csp_header,
    community_embed_hosts_allowed, community_file_titles, community_link_titles,
    community_mask_anon_page, community_mention_labels, community_page_is_anon,
    community_page_row, community_page_row_nodoc,
    community_progress_step, doc, load_shell_work_projects, load_user_permissions, AttachmentInfo,
    FileTitleInfo, LinkTitleRow, PageRow,
};

/// Maximum export / print HTML payload size (20 MiB), matching `DocExport::MAX_BYTES`.
pub const MAX_EXPORT_BYTES: usize = 20_971_520;

const PRINT_CSP: &str = "default-src 'none'; style-src 'self'; script-src 'self'; img-src 'self'; base-uri 'none'; frame-ancestors 'none'; form-action 'none'";

/// Context for rendering a community document to static HTML or Markdown.
pub struct DocRenderCtx {
    pub file_titles: HashMap<Uuid, FileTitleInfo>,
    pub attachment_titles: HashMap<Uuid, AttachmentInfo>,
    pub link_titles: HashMap<Uuid, LinkTitleRow>,
    pub mention_labels: HashMap<i64, String>,
    pub allowed_embed_hosts: HashSet<String>,
    pub print_mode: bool,
}

/// Loads all lookup dictionaries needed to render `row.doc` safely for `viewer`.
pub async fn build_doc_render_ctx(
    state: &CommunityState,
    row: &PageRow,
    viewer: &moa_db::models::UserRow,
    perms: &[PermissionSpec],
    print_mode: bool,
) -> Result<DocRenderCtx, sqlx::Error> {
    let empty_doc = doc::empty_doc();
    let doc_val = row.doc.as_ref().unwrap_or(&empty_doc);
    let extracted = doc::extract_doc(doc_val);
    let pool = state.db.pool();

    let file_titles =
        community_file_titles(pool, &extracted.tbox_file_refs, viewer, perms).await?;
    let attachment_titles =
        community_attachment_titles(pool, &extracted.attachment_refs, row.id).await?;
    let mut page_link_ids = extracted.mention_page_ids.clone();
    for (_, to_id) in &extracted.link_refs {
        if !page_link_ids.contains(to_id) {
            page_link_ids.push(*to_id);
        }
    }
    let link_titles = community_link_titles(pool, &page_link_ids, viewer).await?;
    let mention_labels =
        community_mention_labels(pool, &extracted.mention_user_ids, viewer).await?;
    let allowed_embed_hosts: HashSet<String> = community_embed_hosts_allowed(pool)
        .await?
        .into_iter()
        .collect();

    Ok(DocRenderCtx {
        file_titles,
        attachment_titles,
        link_titles,
        mention_labels,
        allowed_embed_hosts,
        print_mode,
    })
}

/// Renders a validated block document JSON to safe escaped HTML without inline scripts or styles.
pub fn render_doc_html(doc_val: &Value, ctx: &DocRenderCtx) -> String {
    let Some(blocks) = doc_val.get("blocks").and_then(|v| v.as_array()) else {
        return String::new();
    };
    render_blocks_html(blocks, blocks, ctx)
}

fn render_blocks_html(blocks: &[Value], root_blocks: &[Value], ctx: &DocRenderCtx) -> String {
    let mut out = String::new();
    let mut i = 0usize;
    while i < blocks.len() {
        let Some(obj) = blocks[i].as_object() else {
            i += 1;
            continue;
        };
        let btype = obj.get("type").and_then(|v| v.as_str()).unwrap_or("");
        if btype == "bulleted" || btype == "numbered" {
            let tag = if btype == "bulleted" { "ul" } else { "ol" };
            out.push('<');
            out.push_str(tag);
            out.push('>');
            while i < blocks.len() {
                let Some(item_obj) = blocks[i].as_object() else {
                    break;
                };
                if item_obj.get("type").and_then(|v| v.as_str()) != Some(btype) {
                    break;
                }
                let inner = render_rich(item_obj.get("text"), ctx);
                let children = item_obj
                    .get("children")
                    .and_then(|v| v.as_array())
                    .map(|c| render_blocks_html(c, root_blocks, ctx))
                    .unwrap_or_default();
                let _ = write!(out, "<li>{inner}{children}</li>");
                i += 1;
            }
            out.push_str("</");
            out.push_str(tag);
            out.push('>');
            continue;
        }
        out.push_str(&render_single_block_html(obj, root_blocks, ctx));
        i += 1;
    }
    out
}

fn render_single_block_html(
    obj: &serde_json::Map<String, Value>,
    root_blocks: &[Value],
    ctx: &DocRenderCtx,
) -> String {
    let btype = obj.get("type").and_then(|v| v.as_str()).unwrap_or("");
    let bid = obj.get("id").and_then(|v| v.as_str()).unwrap_or("");
    let children_html = obj
        .get("children")
        .and_then(|v| v.as_array())
        .map(|c| render_blocks_html(c, root_blocks, ctx))
        .unwrap_or_default();

    match btype {
        "paragraph" => {
            let text = render_rich(obj.get("text"), ctx);
            if text.is_empty() && children_html.is_empty() {
                String::new()
            } else {
                format!("<p>{text}</p>{children_html}")
            }
        }
        "heading" => {
            let lvl = obj
                .get("level")
                .and_then(|v| v.as_i64())
                .unwrap_or(1)
                .clamp(1, 3);
            let text = render_rich(obj.get("text"), ctx);
            format!(
                "<h{lvl} id=\"block-{}\">{text}</h{lvl}>{children_html}",
                escape_html(bid)
            )
        }
        "to_do" => {
            let checked = obj.get("checked").and_then(|v| v.as_bool()).unwrap_or(false);
            let mark = if checked { "☑" } else { "☐" };
            let text = render_rich(obj.get("text"), ctx);
            format!("<p class=\"doc-todo\">{mark} {text}</p>{children_html}")
        }
        "quote" => {
            let text = render_rich(obj.get("text"), ctx);
            format!("<blockquote><p>{text}</p>{children_html}</blockquote>")
        }
        "callout" => {
            let text = render_rich(obj.get("text"), ctx);
            format!("<div class=\"doc-callout\"><p>{text}</p>{children_html}</div>")
        }
        "toggle" => {
            let text = render_rich(obj.get("text"), ctx);
            format!("<details open><summary>{text}</summary>{children_html}</details>")
        }
        "code" => {
            let code = obj.get("code").and_then(|v| v.as_str()).unwrap_or("");
            format!("<pre><code>{}</code></pre>", escape_html(code))
        }
        "divider" => "<hr>".to_string(),
        "toc" => {
            let mut items = String::new();
            collect_toc_items(root_blocks, ctx, &mut items);
            format!("<nav class=\"doc-toc\"><ul>{items}</ul></nav>")
        }
        "page_link" => {
            let target = obj
                .get("page_id")
                .and_then(|v| v.as_str())
                .and_then(|s| Uuid::parse_str(s).ok());
            if let Some(tid) = target {
                if let Some(info) = ctx.link_titles.get(&tid) {
                    let href = format!("/community/p/{tid}");
                    return format!(
                        "<p><a href=\"{}\">{}</a></p>",
                        escape_html(&href),
                        escape_html(&info.title)
                    );
                }
            }
            "<p>[볼 수 없는 페이지]</p>".to_string()
        }
        "file" | "image" => {
            let fref = obj.get("file_ref").and_then(|v| v.as_str()).unwrap_or("");
            let cap = render_rich(obj.get("caption"), ctx);
            let cap_html = if cap.is_empty() {
                String::new()
            } else {
                format!("<p>{cap}</p>")
            };
            if let Some(raw) = fref.strip_prefix("att:") {
                if let Ok(uuid) = Uuid::parse_str(raw) {
                    if let Some(att) = ctx.attachment_titles.get(&uuid) {
                        let href = format!("/community/api/attachments/{uuid}");
                        let mut label = if btype == "image" {
                            format!("그림: {}", att.original_name)
                        } else {
                            format!("파일: {}", att.original_name)
                        };
                        if btype == "file" {
                            let _ = write!(label, " ({})", format_bytes(att.size_bytes));
                        }
                        return format!(
                            "<p><a href=\"{}\">{}</a></p>{cap_html}",
                            escape_html(&href),
                            escape_html(&label)
                        );
                    }
                }
                return "<p>[볼 수 없는 파일]</p>".to_string();
            }
            if let Some(raw) = fref.strip_prefix("tbox:") {
                if let Ok(uuid) = Uuid::parse_str(raw) {
                    if let Some(file) = ctx.file_titles.get(&uuid) {
                        if btype == "image" && ctx.print_mode && file.mime.starts_with("image/") {
                            let src = format!("/tbox/api/files/{uuid}/preview");
                            return format!(
                                "<figure><img src=\"{}\" alt=\"{}\">{}</figure>",
                                escape_html(&src),
                                escape_html(&file.original_name),
                                if cap.is_empty() {
                                    String::new()
                                } else {
                                    format!("<figcaption>{cap}</figcaption>")
                                }
                            );
                        }
                        let href = format!("/tbox/api/files/{uuid}/download");
                        let mut label = if btype == "image" {
                            format!("그림: {}", file.original_name)
                        } else {
                            format!("파일: {}", file.original_name)
                        };
                        if btype == "file" {
                            let _ = write!(label, " ({})", format_bytes(file.size_bytes));
                        }
                        return format!(
                            "<p><a href=\"{}\">{}</a></p>{cap_html}",
                            escape_html(&href),
                            escape_html(&label)
                        );
                    }
                }
            }
            "<p>[볼 수 없는 파일]</p>".to_string()
        }
        "embed" => {
            let url = obj.get("url").and_then(|v| v.as_str()).unwrap_or("");
            if let Some(host) = doc::embed_host(url) {
                if ctx.allowed_embed_hosts.contains(&host) {
                    let cap = render_rich(obj.get("caption"), ctx);
                    let cap_html = if cap.is_empty() {
                        String::new()
                    } else {
                        format!("<p>{cap}</p>")
                    };
                    return format!(
                        "<p><a href=\"{}\" rel=\"noopener noreferrer\">{}</a></p>{cap_html}",
                        escape_html(url),
                        escape_html(&format!("임베드: {host}"))
                    );
                }
            }
            "<p>[허용되지 않은 임베드]</p>".to_string()
        }
        "table" => {
            let Some(rows) = obj.get("rows").and_then(|v| v.as_array()) else {
                return String::new();
            };
            let header_row = obj
                .get("header_row")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let mut body = String::new();
            for (ridx, r) in rows.iter().enumerate() {
                let Some(cells) = r.as_array() else {
                    continue;
                };
                body.push_str("<tr>");
                let cell_tag = if header_row && ridx == 0 { "th" } else { "td" };
                for c in cells {
                    let rt = c.as_object().and_then(|m| m.get("text")).or(Some(c));
                    let inner = render_rich(rt, ctx);
                    let _ = write!(body, "<{cell_tag}>{inner}</{cell_tag}>");
                }
                body.push_str("</tr>");
            }
            format!("<table>{body}</table>")
        }
        "columns" => {
            let Some(cols) = obj.get("columns").and_then(|v| v.as_array()) else {
                return String::new();
            };
            let mut inner = String::new();
            for col in cols {
                if let Some(cblocks) = col
                    .get("blocks")
                    .and_then(|v| v.as_array())
                    .or_else(|| col.as_array())
                {
                    inner.push_str("<div class=\"doc-col\">");
                    inner.push_str(&render_blocks_html(cblocks, root_blocks, ctx));
                    inner.push_str("</div>");
                }
            }
            format!("<div class=\"doc-columns\">{inner}</div>")
        }
        "button" => {
            let lbl = obj.get("label").and_then(|v| v.as_str()).unwrap_or("");
            format!("<p>{}</p>", escape_html(&format!("[버튼: {lbl}]")))
        }
        "db_view" => "<p>[데이터베이스 보기]</p>".to_string(),
        "synced_block" => children_html,
        _ => String::new(),
    }
}

fn collect_toc_items(blocks: &[Value], ctx: &DocRenderCtx, out: &mut String) {
    for b in blocks {
        let Some(obj) = b.as_object() else {
            continue;
        };
        if obj.get("type").and_then(|v| v.as_str()) == Some("heading") {
            let bid = obj.get("id").and_then(|v| v.as_str()).unwrap_or("");
            let label = render_rich(obj.get("text"), ctx);
            let _ = write!(
                out,
                "<li><a href=\"#block-{}\">{label}</a></li>",
                escape_html(bid)
            );
        }
        if let Some(children) = obj.get("children").and_then(|v| v.as_array()) {
            collect_toc_items(children, ctx, out);
        }
    }
}

fn render_rich(rt: Option<&Value>, ctx: &DocRenderCtx) -> String {
    let Some(arr) = rt.and_then(|v| v.as_array()) else {
        return String::new();
    };
    let mut out = String::new();
    for seg in arr {
        let Some(obj) = seg.as_object() else {
            continue;
        };
        let raw_text = obj
            .get("t")
            .or_else(|| obj.get("text"))
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let marks = obj
            .get("m")
            .or_else(|| obj.get("marks"))
            .and_then(|v| v.as_object());

        if let Some(mention) = marks.and_then(|m| m.get("mention")).and_then(|v| v.as_object()) {
            match mention.get("kind").and_then(|v| v.as_str()) {
                Some("user") => {
                    let uid = mention.get("id").and_then(|v| v.as_i64()).unwrap_or(0);
                    let lbl = ctx
                        .mention_labels
                        .get(&uid)
                        .map(|s| format!("@{s}"))
                        .unwrap_or_else(|| "@볼 수 없음".to_string());
                    let _ = write!(out, "<span class=\"doc-mention\">{}</span>", escape_html(&lbl));
                    continue;
                }
                Some("page") => {
                    let pid = mention
                        .get("id")
                        .and_then(|v| v.as_str())
                        .and_then(|s| Uuid::parse_str(s).ok());
                    if let Some(tid) = pid {
                        if let Some(info) = ctx.link_titles.get(&tid) {
                            let href = format!("/community/p/{tid}");
                            let _ = write!(
                                out,
                                "<a class=\"doc-mention\" href=\"{}\">@{}</a>",
                                escape_html(&href),
                                escape_html(&info.title)
                            );
                            continue;
                        }
                    }
                    out.push_str("<span class=\"doc-mention\">@볼 수 없음</span>");
                    continue;
                }
                Some("date") => {
                    let date_str = mention
                        .get("id")
                        .and_then(|v| v.as_str())
                        .unwrap_or(raw_text);
                    let _ = write!(
                        out,
                        "<span class=\"doc-mention\">{}</span>",
                        escape_html(date_str)
                    );
                    continue;
                }
                _ => {}
            }
        }

        let mut chunk = escape_html(raw_text);
        if let Some(m) = marks {
            if m.get("code").and_then(|v| v.as_bool()) == Some(true) {
                chunk = format!("<code>{chunk}</code>");
            }
            if m.get("bold").and_then(|v| v.as_bool()) == Some(true) {
                chunk = format!("<strong>{chunk}</strong>");
            }
            if m.get("italic").and_then(|v| v.as_bool()) == Some(true) {
                chunk = format!("<em>{chunk}</em>");
            }
            if m.get("underline").and_then(|v| v.as_bool()) == Some(true) {
                chunk = format!("<u>{chunk}</u>");
            }
            if m.get("strike").and_then(|v| v.as_bool()) == Some(true) {
                chunk = format!("<s>{chunk}</s>");
            }
            if let Some(href) = m
                .get("link")
                .and_then(|v| v.as_object())
                .and_then(|l| l.get("href"))
                .and_then(|v| v.as_str())
            {
                if doc::safe_href(href) {
                    chunk = format!(
                        "<a href=\"{}\" rel=\"noopener noreferrer\">{chunk}</a>",
                        escape_html(href)
                    );
                }
            }
        }
        out.push_str(&chunk);
    }
    out
}

/// Renders a validated block document JSON to Markdown (`DocMarkdown.php` parity).
pub fn render_doc_markdown(title: &str, doc_val: &Value, ctx: &DocRenderCtx) -> String {
    let mut out = format!("# {}\n\n", title.trim());
    if let Some(blocks) = doc_val.get("blocks").and_then(|v| v.as_array()) {
        render_blocks_md(blocks, 0, ctx, &mut out);
    }
    out
}

fn render_blocks_md(blocks: &[Value], indent: usize, ctx: &DocRenderCtx, out: &mut String) {
    let pad = "  ".repeat(indent);
    let mut num_idx = 1usize;
    for b in blocks {
        let Some(obj) = b.as_object() else {
            continue;
        };
        let btype = obj.get("type").and_then(|v| v.as_str()).unwrap_or("");
        if btype != "numbered" {
            num_idx = 1;
        }
        let text = render_rich_md(obj.get("text"), ctx);
        match btype {
            "paragraph" => {
                if !text.is_empty() {
                    let _ = writeln!(out, "{pad}{text}\n");
                }
            }
            "heading" => {
                let lvl = obj
                    .get("level")
                    .and_then(|v| v.as_i64())
                    .unwrap_or(1)
                    .clamp(1, 3) as usize;
                let hashes = "#".repeat(lvl);
                let _ = writeln!(out, "{hashes} {text}\n");
            }
            "bulleted" => {
                let _ = writeln!(out, "{pad}- {text}");
            }
            "numbered" => {
                let _ = writeln!(out, "{pad}{num_idx}. {text}");
                num_idx += 1;
            }
            "to_do" => {
                let checked = obj.get("checked").and_then(|v| v.as_bool()).unwrap_or(false);
                let box_str = if checked { "[x]" } else { "[ ]" };
                let _ = writeln!(out, "{pad}- {box_str} {text}");
            }
            "quote" | "callout" => {
                let _ = writeln!(out, "{pad}> {text}\n");
            }
            "code" => {
                let code = obj.get("code").and_then(|v| v.as_str()).unwrap_or("");
                let lang = obj.get("lang").and_then(|v| v.as_str()).unwrap_or("");
                let _ = writeln!(out, "```{lang}\n{code}\n```\n");
            }
            "divider" => {
                out.push_str("---\n\n");
            }
            "page_link" => {
                if let Some(tid) = obj
                    .get("page_id")
                    .and_then(|v| v.as_str())
                    .and_then(|s| Uuid::parse_str(s).ok())
                {
                    if let Some(info) = ctx.link_titles.get(&tid) {
                        let _ = writeln!(out, "[{}](/community/p/{tid})\n", info.title);
                    } else {
                        out.push_str("[볼 수 없는 페이지]\n\n");
                    }
                }
            }
            "file" | "image" => {
                let fref = obj.get("file_ref").and_then(|v| v.as_str()).unwrap_or("");
                if let Some(raw) = fref.strip_prefix("att:") {
                    if let Some(att) = Uuid::parse_str(raw)
                        .ok()
                        .and_then(|u| ctx.attachment_titles.get(&u))
                    {
                        let _ = writeln!(
                            out,
                            "[{}](/community/api/attachments/{})\n",
                            att.original_name, att.public_id
                        );
                    } else {
                        out.push_str("[볼 수 없는 파일]\n\n");
                    }
                } else if let Some(raw) = fref.strip_prefix("tbox:") {
                    if let Some(file) = Uuid::parse_str(raw)
                        .ok()
                        .and_then(|u| ctx.file_titles.get(&u))
                    {
                        let _ = writeln!(
                            out,
                            "[{}](/tbox/api/files/{}/download)\n",
                            file.original_name, file.public_id
                        );
                    } else {
                        out.push_str("[볼 수 없는 파일]\n\n");
                    }
                }
            }
            "table" => {
                if let Some(rows) = obj.get("rows").and_then(|v| v.as_array()) {
                    for (ridx, r) in rows.iter().enumerate() {
                        let Some(cells) = r.as_array() else {
                            continue;
                        };
                        let line: Vec<String> = cells
                            .iter()
                            .map(|c| {
                                let rt = c.as_object().and_then(|m| m.get("text")).or(Some(c));
                                render_rich_md(rt, ctx).replace('|', "\\|")
                            })
                            .collect();
                        let _ = writeln!(out, "| {} |", line.join(" | "));
                        if ridx == 0 {
                            let sep = vec!["---"; line.len()];
                            let _ = writeln!(out, "| {} |", sep.join(" | "));
                        }
                    }
                    out.push('\n');
                }
            }
            "embed" => {
                let url = obj.get("url").and_then(|v| v.as_str()).unwrap_or("");
                if let Some(host) = doc::embed_host(url) {
                    if ctx.allowed_embed_hosts.contains(&host) {
                        let _ = writeln!(out, "[임베드: {host}]({url})\n");
                    } else {
                        out.push_str("[허용되지 않은 임베드]\n\n");
                    }
                }
            }
            "button" => {
                let lbl = obj.get("label").and_then(|v| v.as_str()).unwrap_or("");
                let _ = writeln!(out, "[버튼: {lbl}]\n");
            }
            _ => {}
        }
        if let Some(children) = obj.get("children").and_then(|v| v.as_array()) {
            render_blocks_md(children, indent + 1, ctx, out);
        }
    }
}

fn render_rich_md(rt: Option<&Value>, ctx: &DocRenderCtx) -> String {
    let Some(arr) = rt.and_then(|v| v.as_array()) else {
        return String::new();
    };
    let mut out = String::new();
    for seg in arr {
        let Some(obj) = seg.as_object() else {
            continue;
        };
        let raw = obj
            .get("t")
            .or_else(|| obj.get("text"))
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let marks = obj
            .get("m")
            .or_else(|| obj.get("marks"))
            .and_then(|v| v.as_object());
        if let Some(mention) = marks.and_then(|m| m.get("mention")).and_then(|v| v.as_object()) {
            match mention.get("kind").and_then(|v| v.as_str()) {
                Some("user") => {
                    let uid = mention.get("id").and_then(|v| v.as_i64()).unwrap_or(0);
                    let lbl = ctx
                        .mention_labels
                        .get(&uid)
                        .map(|s| format!("@{s}"))
                        .unwrap_or_else(|| "@볼 수 없음".to_string());
                    out.push_str(&lbl);
                    continue;
                }
                Some("page") => {
                    let pid = mention
                        .get("id")
                        .and_then(|v| v.as_str())
                        .and_then(|s| Uuid::parse_str(s).ok());
                    if let Some(tid) = pid {
                        if let Some(info) = ctx.link_titles.get(&tid) {
                            let _ = write!(out, "[@{}](/community/p/{tid})", info.title);
                            continue;
                        }
                    }
                    out.push_str("@볼 수 없음");
                    continue;
                }
                Some("date") => {
                    let d = mention
                        .get("id")
                        .and_then(|v| v.as_str())
                        .unwrap_or(raw);
                    out.push_str(d);
                    continue;
                }
                _ => {}
            }
        }
        let mut s = raw.to_string();
        if let Some(m) = marks {
            if let Some(href) = m
                .get("link")
                .and_then(|v| v.as_object())
                .and_then(|l| l.get("href"))
                .and_then(|v| v.as_str())
            {
                if doc::safe_href(href) {
                    s = format!("[{s}]({href})");
                }
            }
        }
        out.push_str(&s);
    }
    out
}

fn format_bytes(bytes: i64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}

pub struct CommunityAppShellParams<'a> {
    pub module: ShellModule,
    pub cafe_area: bool,
    pub title: &'a str,
    pub active_nav: &'a str,
    pub page_key: &'a str,
    pub help_key: Option<&'a str>,
    pub msg_top: bool,
    pub page_kind: Option<&'a str>,
    pub body_html: &'a str,
    pub extra_defer_scripts: &'a [&'a str],
    pub page_css: &'a [&'a str],
}

pub async fn render_community_app_shell(
    state: &CommunityState,
    headers: &HeaderMap,
    session: &SessionUser,
    params: CommunityAppShellParams<'_>,
) -> String {
    let prefs: DesignPrefs = parse_design_prefs(headers, session.user.high_contrast);
    let collapsed = sidebar_collapsed(headers);
    let page_user = to_page_user(&session.user);
    let pool = state.db.pool();

    let palette_ver = Some(crate::boards_handlers::palette_version_from_db(pool).await);
    let mut sidebar_projects = Vec::new();
    let mut sidebar_projects_more = false;
    if params.module == ShellModule::Community && !params.cafe_area {
        if let Ok(perms) = load_user_permissions(pool, &session.user.role).await {
            if let Ok((items, more)) =
                load_shell_work_projects(pool, &session.user, &perms, 10, false, false).await
            {
                sidebar_projects = items
                    .into_iter()
                    .map(|p| ShellProjectItem {
                        id: p.id,
                        title: p.title,
                        color: p.color,
                        purpose: p.purpose,
                        can_delete: p.can_delete,
                    })
                    .collect();
                sidebar_projects_more = more;
            }
        }
    }

    let acting_team_name = if session.acting {
        if let Some(tid) = session.user.team_id {
            sqlx::query_scalar::<_, String>("SELECT name FROM teams WHERE id = $1")
                .bind(tid)
                .fetch_optional(pool)
                .await
                .ok()
                .flatten()
        } else {
            None
        }
    } else {
        None
    };

    let real_role = session.real_role.as_str();
    let opts = ShellOptions {
        title: params.title,
        active_nav: params.active_nav,
        page_key: params.page_key,
        msg_top: params.msg_top,
        help_key: params.help_key,
        alerts_pwa: false,
        acting: session.acting,
        real_role,
        acting_team_name: acting_team_name.as_deref(),
        sidebar_collapsed: collapsed,
    };
    let extra = ModuleShellExtra {
        module: params.module,
        cafe_area: params.cafe_area,
        palette_ver: palette_ver.as_deref(),
        page_css: params.page_css,
        extra_defer_scripts: params.extra_defer_scripts,
        page_kind: params.page_kind,
        sidebar_projects: &sidebar_projects,
        sidebar_projects_more,
    };

    render_module_shell(
        &state.config.public_assets_dir,
        &state.config.repo_root,
        &prefs,
        &page_user,
        &opts,
        &extra,
        params.body_html,
    )
}

/// Renders Community Work Home (`GET /community/`), mirroring `src/community/handlers/work_home_page.php`.
pub async fn work_home_page(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    if matches!(
        query.get("view").map(String::as_str),
        Some("mine" | "feed" | "shared" | "discover")
    ) {
        return crate::memories_handlers::memories_page(State(state), Extension(ctx), headers).await;
    }
    if ["space", "space_id", "q", "trash", "page", "database"]
        .iter()
        .any(|k| query.contains_key(*k))
    {
        return home_page(State(state), Extension(ctx), headers, false).await;
    }

    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.read",
        "GET /",
        true,
        false,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let can_write = can_community_write(&session.user.role);
    let work_name = session
        .user
        .display_name
        .as_deref()
        .filter(|s| !s.is_empty())
        .unwrap_or(&session.user.username);
    let kst = FixedOffset::east_opt(9 * 3600).expect("KST offset");
    let now_kst = kst.from_utc_datetime(&Utc::now().naive_utc());
    let weekday_kr = match now_kst.weekday() {
        chrono::Weekday::Mon => "월",
        chrono::Weekday::Tue => "화",
        chrono::Weekday::Wed => "수",
        chrono::Weekday::Thu => "목",
        chrono::Weekday::Fri => "금",
        chrono::Weekday::Sat => "토",
        chrono::Weekday::Sun => "일",
    };
    let work_day = format!("{} ({weekday_kr})", now_kst.format("%Y-%m-%d"));

    let perms = match load_user_permissions(state.db.pool(), &session.user.role).await {
        Ok(p) => p,
        Err(_) => return no_store_html(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류".to_string()),
    };
    let (projects, projects_more) =
        load_shell_work_projects(state.db.pool(), &session.user, &perms, 24, false, true)
            .await
            .unwrap_or_default();

    let add_btn = if can_write {
        r##"          <button id="work-home-add" class="btn" type="button" data-work-new-task aria-haspopup="dialog">
            <span class="icon" data-icon="plus"></span><span>작업 추가</span>
          </button>
"##
    } else {
        ""
    };
    let new_project_btn = if can_write {
        r##"          <button id="work-home-new-project" class="btn btn--quiet btn--small" type="button" data-work-new-project aria-haspopup="dialog">
            <span class="icon" data-icon="plus"></span><span>프로젝트</span>
          </button>
"##
    } else {
        ""
    };

    let proj_count = projects.len();
    let projects_body = if projects.is_empty() {
        let msg = if can_write {
            "아직 프로젝트가 없어요. 「＋ 프로젝트」로 섹션과 보기가 갖춰진 프로젝트를 만들어 보세요."
        } else {
            "볼 수 있는 프로젝트가 없어요."
        };
        format!(r#"        <p class="asana-widget__empty muted">{msg}</p>"#)
    } else {
        let mut cards = String::from(r#"        <div class="card-grid">"#);
        cards.push('\n');
        for p in &projects {
            let pid = escape_html(&p.id);
            let ptitle = escape_html(&p.title);
            let color_cls = match p.color.as_deref() {
                Some(c) if matches!(c, "peach" | "lilac" | "mint" | "sand") => format!(" moa-{c}"),
                _ => String::new(),
            };
            let step = community_progress_step(p.done, p.total);
            let _ = writeln!(
                cards,
                r##"          <a class="card card--link" href="/community/p/{pid}">
            <span class="task-color task-color--lg{color_cls}" aria-hidden="true"></span>
            <span class="card__body">
              <span class="card__title">{ptitle}</span>
              <span class="progress-line">
                <span class="progress {step}" role="progressbar" aria-valuemin="0" aria-valuemax="{total}" aria-valuenow="{done}" aria-label="완료 {done}/{total}"></span>
                <span class="progress__text">{done}/{total}</span>
              </span>
            </span>
          </a>"##,
                done = p.done,
                total = p.total
            );
        }
        cards.push_str("        </div>");
        if projects_more {
            cards.push_str("\n        <p class=\"help\">더 많은 프로젝트는 검색(Ctrl K)으로 찾을 수 있어요.</p>");
        }
        cards
    };

    let name_esc = escape_html(work_name);
    let day_esc = escape_html(&work_day);
    let body = format!(
        r##"    <div id="work-home" class="work-stack asana-home">
      <header class="page-head asana-home-hero" id="work-home-welcome">
        <div class="asana-home-hero__top">
          <p class="asana-home-hero__date">{day_esc}</p>
          <h1 id="work-home-title" class="page-head__title">안녕하세요, {name_esc} 님</h1>
        </div>
        <div id="work-home-stats" class="asana-stat-pills" aria-label="내 업무 요약">
          <a class="asana-stat-pill" href="/community/my-tasks"><span class="muted">예정 작업</span> <strong id="work-stat-open">0</strong></a>
          <a class="asana-stat-pill asana-stat-pill--late" href="/community/my-tasks"><span class="muted">기한 초과</span> <strong id="work-stat-late">0</strong></a>
          <span class="asana-stat-pill"><span class="muted">완료됨</span> <strong id="work-stat-done">0</strong></span>
          <a class="asana-stat-pill" href="/community/inbox"><span class="muted">수신함</span> <strong id="work-stat-inbox">0</strong></a>
        </div>
        <div class="page-head__actions asana-home-hero__actions">
          <button type="button" class="btn btn--quiet" data-usage-guide-open>
            <span class="icon" data-icon="help"></span><span>사용 방법</span>
          </button>
          <a id="work-home-docs" class="btn btn--quiet" href="/community/workspace">
            <span class="icon" data-icon="files"></span><span>내 문서</span>
          </a>
          <button id="work-home-layout-btn" type="button" class="btn btn--quiet" aria-haspopup="dialog">
            <span class="icon" data-icon="grid"></span><span>위젯 설정</span>
          </button>
{add_btn}        </div>
      </header>

      <p id="msg" class="msg" role="alert" aria-live="polite"></p>

      <p id="work-home-notice" class="notice notice--recommend" hidden>
        <span class="badge">공지</span>
        <a id="work-home-notice-link" href="/community/"></a>
      </p>

      <div id="work-home-grid" class="asana-home-grid">
        <section id="work-home-tasks" class="panel asana-widget" aria-labelledby="work-home-tasks-title" data-widget-key="tasks">
          <div class="asana-widget__head">
            <div class="toolbar">
              <h2 id="work-home-tasks-title" class="panel__title">내 작업</h2>
              <div class="toolbar__actions">
                <button type="button" class="btn btn--quiet btn--small" data-widget-span="tasks" aria-pressed="false" aria-label="내 작업 전폭으로 넓히기">전폭</button>
              </div>
            </div>
            <div class="asana-widget-tabs" role="tablist" aria-label="내 작업 분류">
              <button type="button" class="project-tab is-active" role="tab" data-home-task-tab="upcoming" aria-selected="true">예정</button>
              <button type="button" class="project-tab" role="tab" data-home-task-tab="overdue" aria-selected="false">기한 초과</button>
              <button type="button" class="project-tab" role="tab" data-home-task-tab="completed" aria-selected="false">완료됨</button>
            </div>
          </div>
          <section class="asana-widget__body task-list task-inbox" aria-label="내 작업 요약" data-widget-body="tasks">
            <ul id="work-home-rows" class="task-list__rows"></ul>
            <p id="work-home-empty" class="asana-widget__empty muted" hidden></p>
          </section>
          <div class="asana-widget__foot">
            <span id="work-home-tasks-summary" class="muted">예정 0건</span>
            <a id="work-home-all" class="btn btn--quiet btn--small" href="/community/my-tasks">모두 보기</a>
          </div>
        </section>

        <section id="work-projects" class="panel asana-widget" aria-labelledby="work-projects-title" data-widget-key="projects">
          <div class="asana-widget__head">
            <div class="toolbar">
              <h2 id="work-projects-title" class="panel__title">내 프로젝트</h2>
              <div class="toolbar__actions">
{new_project_btn}                <button type="button" class="btn btn--quiet btn--small" data-widget-span="projects" aria-pressed="false" aria-label="내 프로젝트 전폭으로 넓히기">전폭</button>
              </div>
            </div>
          </div>
          <div class="asana-widget__body asana-project-grid" data-widget-body="projects">
{projects_body}
          </div>
          <div class="asana-widget__foot">
            <span id="work-projects-summary" class="muted">진행률은 내가 볼 수 있는 작업만 세요 ({proj_count}개)</span>
            <a class="btn btn--quiet btn--small" href="/community/workspace">문서 · 공간</a>
          </div>
        </section>

        <section id="work-home-delegated" class="panel asana-widget" aria-labelledby="work-home-delegated-title" data-widget-key="delegated">
          <div class="asana-widget__head">
            <div class="toolbar">
              <h2 id="work-home-delegated-title" class="panel__title">내가 배정한 작업</h2>
              <div class="toolbar__actions">
                <span id="work-home-delegated-count" class="badge" hidden>0</span>
                <button type="button" class="btn btn--quiet btn--small" data-widget-span="delegated" aria-pressed="false" aria-label="내가 배정한 작업 전폭으로 넓히기">전폭</button>
              </div>
            </div>
          </div>
          <section class="asana-widget__body task-list" aria-label="위임한 작업" data-widget-body="delegated">
            <ul id="work-home-delegated-rows" class="task-list__rows"></ul>
            <p id="work-home-delegated-empty" class="asana-widget__empty muted" hidden></p>
          </section>
          <div class="asana-widget__foot">
            <span id="work-home-delegated-summary" class="muted">미완료 0건</span>
            <a class="btn btn--quiet btn--small" href="/community/my-tasks">내 작업 보기</a>
          </div>
        </section>

        <section id="work-home-inbox-preview" class="panel asana-widget" aria-labelledby="work-home-inbox-title" data-widget-key="inbox">
          <div class="asana-widget__head">
            <div class="toolbar">
              <h2 id="work-home-inbox-title" class="panel__title">수신함 활동</h2>
              <div class="toolbar__actions">
                <button type="button" class="btn btn--quiet btn--small" data-widget-span="inbox" aria-pressed="false" aria-label="수신함 활동 전폭으로 넓히기">전폭</button>
              </div>
            </div>
          </div>
          <section class="asana-widget__body task-list" aria-label="최근 수신함 알림" data-widget-body="inbox">
            <ul id="work-home-inbox-rows" class="task-list__rows"></ul>
            <p id="work-home-inbox-empty" class="asana-widget__empty muted" hidden></p>
          </section>
          <div class="asana-widget__foot">
            <span id="work-home-inbox-summary" class="muted">안 읽음 0건</span>
            <a class="btn btn--quiet btn--small" href="/community/inbox">수신함 열기</a>
          </div>
        </section>
      </div>

      <dialog id="work-home-layout-dialog" class="modal modal--form" aria-labelledby="work-home-layout-title">
        <div class="modal__head">
          <h2 id="work-home-layout-title" class="modal__title">위젯 설정</h2>
          <button class="btn btn--icon btn--plain" type="button" data-home-layout-close aria-label="닫기">
            <span class="icon" data-icon="x"></span>
          </button>
        </div>
        <div class="modal__body">
          <p class="muted">업무 홈 위젯의 표시 여부, 순서, 폭(반폭·전폭)을 조정합니다.</p>
          <div class="toolbar">
            <button id="work-home-layout-reset" type="button" class="btn btn--quiet btn--small">기본 배치로 되돌리기</button>
          </div>
          <p id="work-home-layout-msg" class="msg" role="alert" aria-live="polite"></p>
          <ul id="work-home-layout-list" class="list" aria-label="업무 홈 위젯 목록"></ul>
        </div>
        <div class="form-actions">
          <button type="button" class="btn btn--quiet" data-home-layout-close>닫기</button>
          <button id="work-home-layout-save" type="button" class="btn">적용하기</button>
        </div>
      </dialog>
    </div>
    <aside id="task-pane" class="task-pane" aria-label="작업 상세" hidden></aside>"##
    );

    let html = render_community_app_shell(
        &state,
        &headers,
        &session,
        CommunityAppShellParams {
            module: ShellModule::Community,
            cafe_area: false,
            title: "홈",
            active_nav: "community-overview",
            page_key: "community-overview",
            help_key: Some("community-today"),
            msg_top: true,
            page_kind: None,
            body_html: &body,
            extra_defer_scripts: &[],
            page_css: &["community/community.css"],
        },
    )
    .await;
    no_store_html(StatusCode::OK, html)
}

/// Renders Community Workspace / Suggestions / Procedures / Automations (`src/community/handlers/home_page.php`).
pub async fn home_page(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    is_suggestions: bool,
) -> Response {
    let route_pat = if is_suggestions {
        "GET /suggestions"
    } else {
        "GET /workspace"
    };
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.read",
        route_pat,
        true,
        false,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let can_write = can_community_write(&session.user.role);
    let write_hidden = if can_write { "" } else { " hidden" };
    let space_sub = if can_write {
        "메모·업무 방법·인수인계를 문서로 남기세요. 개인 문서는 비공개로 시작하고, 문서마다 공개 범위를 고를 수 있어요."
    } else {
        "손님 계정은 읽기만 합니다. 공유받은 페이지와 볼 수 있는 게시판 글을 읽을 수 있습니다."
    };
    let moa_usage = render_moa_usage_guide(true, can_write);

    let body = format!(
        r##"    <header class="page-head">
      <div class="page-head__text">
        <h1 class="page-head__title" id="community-space-title">내 문서</h1>
        <p id="community-space-sub" class="page-head__sub">{space_sub}</p>
      </div>
      <div class="page-head__actions">
        <button type="button" class="btn btn--quiet" data-help-open>
          <span class="icon" data-icon="help"></span><span>사용 방법</span>
        </button>
        <details id="community-more" class="menu">
          <summary class="btn btn--quiet"><span class="icon" data-icon="chevron"></span>더보기</summary>
          <div class="menu__list">
            <button id="community-template-new" class="menu__item" type="button" aria-haspopup="dialog"{write_hidden}>
              <span class="icon" data-icon="files"></span>템플릿에서 만들기
            </button>
            <button id="community-trash" class="menu__item" type="button" aria-haspopup="dialog">
              <span class="icon" data-icon="trash"></span>내 휴지통
            </button>
            <button id="community-popular" class="menu__item" type="button" aria-haspopup="dialog" hidden>
              <span class="icon" data-icon="log"></span>많이 읽힌 문서
            </button>
            <button id="community-embed-admin" class="menu__item" type="button" aria-haspopup="dialog" hidden>
              <span class="icon" data-icon="shield"></span>임베드 허용 목록
            </button>
            <button id="community-palettes" class="menu__item" type="button" aria-haspopup="dialog" hidden>
              <span class="icon" data-icon="settings"></span>팔레트 관리
            </button>
          </div>
        </details>
        <button id="community-new" class="btn" type="button"{write_hidden}>
          <span class="icon" data-icon="plus"></span>새 문서
        </button>
      </div>
    </header>

    {moa_usage}

    <section class="panel panel--tight" id="community-home-fav" aria-labelledby="community-home-fav-title" hidden>
      <div class="panel__head">
        <h2 class="panel__title" id="community-home-fav-title">즐겨찾기</h2>
      </div>
      <div id="community-home-fav-list"></div>
    </section>

    <section class="panel panel--tight" id="community-home-recent" aria-labelledby="community-home-recent-title" hidden>
      <div class="panel__head">
        <h2 class="panel__title" id="community-home-recent-title">최근</h2>
      </div>
      <div id="community-home-recent-list"></div>
    </section>

    <p id="msg" class="msg" role="alert" aria-live="polite"></p>

    <div class="moa-documents-heading" id="moa-my-documents"><h2>문서 목록</h2></div>
    <div class="toolbar">
      <label id="community-space-label" class="muted" for="community-space" hidden>공간</label>
      <select id="community-space" hidden aria-label="공간 고르기"></select>
      <input id="community-search" type="search" placeholder="제목·내용으로 찾기" maxlength="100"
             autocomplete="off" spellcheck="false">
      <label class="muted" for="community-verify">검증</label>
      <select id="community-verify" aria-label="검증으로 거르기">
        <option value="">전체</option><option value="verified">검증됨</option><option value="expired">검증 만료</option><option value="none">검증 없음</option>
      </select>
      <label class="muted" for="community-due">기한</label>
      <select id="community-due" aria-label="기한으로 거르기">
        <option value="">전체</option><option value="overdue">기한 지남</option><option value="today">오늘</option><option value="week">이번 7일</option>
      </select>
      <label id="community-status-label" class="muted" for="community-status">상태</label>
      <select id="community-status" aria-label="상태로 거르기">
        <option value="">전체</option>
        <option value="none">없음</option>
        <option value="todo">할 일</option>
        <option value="doing">진행</option>
        <option value="review">검토</option>
        <option value="done">완료</option>
        <option value="hold">보류</option>
      </select>
      <span id="community-count" class="muted"></span>
      <button id="community-select" class="btn btn--quiet" type="button" aria-pressed="false" aria-controls="community-tree community-list"{write_hidden}>
        <span class="icon" data-icon="check"></span><span id="community-select-label">선택하기</span>
      </button>
    </div>

    <div class="toolbar" id="community-bulk-bar" role="group" aria-label="고른 페이지로 할 일" hidden>
      <span id="community-bulk-count" aria-live="polite"></span>
      <button id="community-bulk-all" class="btn btn--small btn--quiet" type="button">현재 목록 전체 선택</button>
      <button id="community-bulk-clear" class="btn btn--small btn--quiet" type="button">선택 해제</button>
      <button id="community-bulk-move" class="btn btn--icon" type="button" aria-label="옮기기" aria-haspopup="dialog">
        <span class="icon" data-icon="files"></span>
      </button>
      <button id="community-bulk-fav" class="btn btn--icon" type="button" aria-label="즐겨찾기에 넣기">
        <span class="icon" data-icon="star"></span>
      </button>
      <button id="community-bulk-trash" class="btn btn--icon" type="button" aria-label="지우기" aria-haspopup="dialog">
        <span class="icon" data-icon="trash"></span>
      </button>
      <button id="community-bulk-done" class="btn btn--icon" type="button" aria-label="선택 끝내기" aria-keyshortcuts="Escape">
        <span class="icon" data-icon="x"></span>
      </button>
    </div>
    <p id="community-bulk-note" class="help" aria-live="polite" hidden></p>

    <section class="panel panel--tight" id="community-bulk-panel" aria-labelledby="community-bulk-title" hidden>
      <div class="panel__head">
        <h2 class="panel__title" id="community-bulk-title" tabindex="-1"></h2>
        <p class="panel__sub">한 번에 하나씩 차례로 보냅니다. 할 수 없는 페이지는 그 페이지만 거부되고 이유가 여기 남습니다.</p>
      </div>
      <div class="table-wrap list--scroll">
        <table class="files upload-status">
          <thead><tr><th scope="col">페이지</th><th scope="col">상태</th></tr></thead>
          <tbody id="community-bulk-body"></tbody>
        </table>
      </div>
      <div id="community-bulk-stop" class="notice" role="alert" hidden>
        <p class="notice__title" id="community-bulk-stop-text"></p>
        <div class="toolbar">
          <a id="community-bulk-login" class="btn btn--quiet btn--small" href="/tbox/login?to=community" target="_blank" rel="noopener noreferrer">로그인 화면 열기</a>
          <button id="community-bulk-resume" class="btn btn--quiet btn--small" type="button">이어서 하기</button>
        </div>
      </div>
      <div class="table-foot">
        <span id="community-bulk-summary" role="status" aria-live="polite"></span>
        <div class="form-actions">
          <button id="community-bulk-undo" class="btn btn--quiet btn--small" type="button" hidden>되돌리기</button>
          <button id="community-bulk-close" class="btn btn--quiet btn--small" type="button">닫기</button>
        </div>
      </div>
    </section>

    <section id="community-shared-wrap" hidden>
      <div class="toolbar">
        <p class="nav-title">공유받은 페이지</p>
        <span id="community-shared-count" class="muted"></span>
      </div>
      <div id="community-shared" class="card-grid"></div>
    </section>

    <section id="community-tree" class="panel page-tree" aria-live="polite"></section>

    <section id="community-list" class="card-grid" aria-live="polite" hidden></section>
    <div class="q-empty-state"><span class="q-empty-icon" aria-hidden="true">✧</span><p id="community-empty" class="muted" hidden>아직 페이지가 없습니다. 「새 페이지」로 시작하세요.</p><button type="button" class="btn btn--quiet q-empty-community" data-ux-community-start{write_hidden}>새 페이지로 시작하기</button></div>

    <dialog id="bulk-move-dialog" class="modal" aria-labelledby="bulk-move-title">
      <div class="modal__head">
        <h2 id="bulk-move-title" class="modal__title">고른 페이지 옮기기</h2>
        <p id="bulk-move-meta" class="muted"></p>
        <button class="btn btn--icon btn--plain" type="button" data-bulk-move-close aria-label="닫기">
          <span class="icon" data-icon="x"></span>
        </button>
      </div>
      <div class="modal__body">
        <p class="muted">새 상위 페이지를 고르세요. 하위 페이지도 함께 따라갑니다. 부모와 그 하위를 함께 골랐으면 하위는 부모와 함께 옮겨집니다.</p>
        <p id="bulk-move-msg" class="msg" role="alert" aria-live="polite"></p>
        <div id="bulk-move-tree" class="move-tree" role="listbox" aria-label="새 상위 페이지"></div>
      </div>
      <div class="form-actions">
        <button class="btn btn--quiet" type="button" data-bulk-move-close>닫기</button>
        <button id="bulk-move-confirm" class="btn" type="button">여기로 옮기기</button>
      </div>
    </dialog>

    <dialog id="bulk-delete-dialog" class="modal" aria-labelledby="bulk-delete-title">
      <div class="modal__head">
        <h2 id="bulk-delete-title" class="modal__title">고른 페이지를 지울까요?</h2>
        <button class="btn btn--icon btn--plain" type="button" data-bulk-delete-close aria-label="닫기">
          <span class="icon" data-icon="x"></span>
        </button>
      </div>
      <div class="modal__body">
        <p id="bulk-delete-lead"></p>
        <p class="muted">30일 안에는 휴지통에서 되살릴 수 있습니다. 하위 페이지도 함께 지워지고 함께 돌아옵니다. 지울 수 없는 페이지는 그 페이지만 거부되고 이유가 진행 표에 남습니다.</p>
      </div>
      <div class="form-actions">
        <button class="btn btn--quiet" type="button" data-bulk-delete-close>닫기</button>
        <button id="bulk-delete-confirm" class="btn btn--danger" type="button">지우기</button>
      </div>
    </dialog>

    <dialog id="trash-dialog" class="modal" aria-labelledby="trash-title">
      <div class="modal__head">
        <h2 id="trash-title" class="modal__title">내 휴지통</h2>
        <p id="trash-meta" class="muted"></p>
        <button class="btn btn--icon btn--plain" type="button" data-trash-close aria-label="닫기">
          <span class="icon" data-icon="x"></span>
        </button>
      </div>
      <div class="modal__body">
        <p id="trash-msg" class="msg" role="alert" aria-live="polite"></p>
        <div class="toolbar" id="trash-bulk-bar" role="group" aria-label="고른 페이지로 할 일" hidden>
          <span id="trash-bulk-count" aria-live="polite"></span>
          <button id="trash-bulk-restore" class="btn btn--quiet btn--small" type="button">
            <span class="icon" data-icon="restore"></span>되살리기
          </button>
        </div>
        <section id="trash-bulk-panel" aria-labelledby="trash-bulk-title" hidden>
          <p class="nav-title" id="trash-bulk-title" tabindex="-1"></p>
          <div class="table-wrap">
            <table class="files upload-status">
              <thead><tr><th scope="col">페이지</th><th scope="col">상태</th></tr></thead>
              <tbody id="trash-bulk-body"></tbody>
            </table>
          </div>
          <div id="trash-bulk-stop" class="notice" role="alert" hidden>
            <p class="notice__title" id="trash-bulk-stop-text"></p>
            <div class="toolbar">
              <a id="trash-bulk-login" class="btn btn--quiet btn--small" href="/tbox/login?to=community" target="_blank" rel="noopener noreferrer">로그인 화면 열기</a>
              <button id="trash-bulk-resume" class="btn btn--quiet btn--small" type="button">이어서 하기</button>
            </div>
          </div>
          <p id="trash-bulk-summary" class="muted" role="status" aria-live="polite"></p>
        </section>
        <div class="table-wrap">
          <table class="files">
            <thead>
              <tr><th aria-labelledby="trash-title-head"><input type="checkbox" id="trash-check-all" data-bulk aria-label="휴지통의 페이지 모두 고르기"><span id="trash-title-head">제목</span></th><th>공간</th><th>함께 지운 하위</th><th>지운 때</th><th></th></tr>
            </thead>
            <tbody id="trash-body"></tbody>
          </table>
        </div>
        <p id="trash-empty" class="muted" hidden>휴지통이 비어 있습니다.</p>
      </div>
      <div class="form-actions">
        <button class="btn btn--quiet" type="button" data-trash-close>닫기</button>
      </div>
    </dialog>

    <dialog id="popular-dialog" class="modal" aria-labelledby="popular-title">
      <div class="modal__head">
        <h2 id="popular-title" class="modal__title">많이 읽힌 문서</h2>
        <p id="popular-meta" class="muted"></p>
        <button class="btn btn--icon btn--plain" type="button" data-popular-close aria-label="닫기">
          <span class="icon" data-icon="x"></span>
        </button>
      </div>
      <div class="modal__body">
        <p id="popular-msg" class="msg" role="alert" aria-live="polite"></p>
        <div class="table-wrap">
          <table class="files">
            <thead>
              <tr><th>순위</th><th>제목</th><th>공간</th><th>조회(사람 × 날)</th><th>읽은 사람</th></tr>
            </thead>
            <tbody id="popular-body"></tbody>
          </table>
        </div>
        <p id="popular-empty" class="muted" hidden>지난 30일에 사내 공개 페이지를 읽은 기록이 없습니다.</p>
      </div>
      <div class="form-actions">
        <button class="btn btn--quiet" type="button" data-popular-close>닫기</button>
      </div>
    </dialog>

    <dialog id="embed-dialog" class="modal" aria-labelledby="embed-title">
      <div class="modal__head">
        <h2 id="embed-title" class="modal__title">임베드 허용 목록</h2>
        <p id="embed-meta" class="muted"></p>
        <button class="btn btn--icon btn--plain" type="button" data-embed-close aria-label="닫기">
          <span class="icon" data-icon="x"></span>
        </button>
      </div>
      <div class="modal__body">
        <p id="embed-msg" class="msg" role="alert" aria-live="polite"></p>
        <div class="toolbar">
          <label class="muted" for="embed-host">호스트</label>
          <input id="embed-host" class="input" type="text" maxlength="253" autocomplete="off" spellcheck="false" placeholder="www.youtube.com">
          <button id="embed-add" class="btn btn--quiet btn--small" type="button">더하기</button>
        </div>
        <p class="muted">사용자가 HTML·스크립트를 올릴 수 있는 사이트(codepen.io · jsfiddle.net · docs.google.com · sites.google.com 등)는 넣지 마세요 — 페이지를 고칠 수 있는 누구나 그 사이트에 만든, 스크립트가 도는 틀을 넣을 수 있습니다. 영상처럼 내용을 그 사이트가 관리하는 곳만 넣습니다.</p>
        <div class="table-wrap">
          <table class="files">
            <thead>
              <tr><th>호스트</th><th>더한 사람</th><th>더한 때</th><th></th></tr>
            </thead>
            <tbody id="embed-body"></tbody>
          </table>
        </div>
        <p id="embed-empty" class="muted" hidden>허용한 사이트가 없습니다. 임베드를 넣을 수 없습니다.</p>
      </div>
      <div class="form-actions">
        <button class="btn btn--quiet" type="button" data-embed-close>닫기</button>
      </div>
    </dialog>

    <dialog id="palette-dialog" class="modal modal--form modal--stack" aria-labelledby="palette-title">
      <div class="modal__head">
        <h2 id="palette-title" class="modal__title">팔레트 관리</h2>
        <button class="btn btn--icon btn--plain" type="button" data-palette-close aria-label="닫기">
          <span class="icon" data-icon="x"></span>
        </button>
      </div>
      <div class="modal__body">
        <p id="palette-msg" class="msg" role="alert" aria-live="polite"></p>
        <p class="muted">회사 색을 이름으로 12개까지 등록합니다. 글에는 이름이 저장되어, 색을 고치면 그 색을 쓴 글이 모두 새 색으로 보이고, 빼면 색 없이 보입니다. 이름은 나중에 바꿀 수 없습니다.</p>
        <ul id="palette-list" class="list list--scroll" aria-label="등록한 색" hidden></ul>
        <p id="palette-empty" class="muted" hidden>등록한 색이 없습니다.</p>
        <form id="palette-form" class="form form--grid" novalidate>
          <label class="field">
            <span class="field__label">이름 (필수 — 영어 소문자·숫자·붙임표)</span>
            <input id="palette-name" type="text" pattern="[a-z0-9-]{{1,20}}" maxlength="20" autocomplete="off" spellcheck="false" autocapitalize="off" placeholder="brand-blue">
          </label>
          <label class="field">
            <span class="field__label">밝은 화면 색</span>
            <input id="palette-light" type="color">
          </label>
          <label class="field">
            <span class="field__label">어두운 화면 색</span>
            <input id="palette-dark" type="color">
          </label>
          <p id="palette-form-warn" class="field--full"></p>
          <p id="palette-count" class="muted field--full"></p>
        </form>
      </div>
      <div class="form-actions">
        <button class="btn btn--quiet" type="button" data-palette-close>닫기</button>
        <button id="palette-add" class="btn" type="submit" form="palette-form">더하기</button>
      </div>
    </dialog>

    <dialog id="template-dialog" class="modal" aria-labelledby="template-title">
      <div class="modal__head">
        <h2 id="template-title" class="modal__title">템플릿에서 새 페이지</h2>
        <button class="btn btn--icon btn--plain" type="button" data-template-close aria-label="닫기">
          <span class="icon" data-icon="x"></span>
        </button>
      </div>
      <div class="modal__body">
        <p id="template-msg" class="msg" role="alert" aria-live="polite"></p>
        <section id="template-list-wrap">
          <p class="muted">템플릿의 제목·본문으로 새 페이지를 만듭니다. 첨부 파일은 따라오지 않습니다.</p>
          <div class="table-wrap">
            <table class="files">
              <thead>
                <tr><th>이름</th><th>범위</th><th>만든 사람</th><th></th></tr>
              </thead>
              <tbody id="template-body"></tbody>
            </table>
          </div>
          <p id="template-empty" class="muted" hidden>쓸 수 있는 템플릿이 없습니다.</p>
        </section>
        <section id="template-preview" hidden>
          <div class="toolbar">
            <p id="template-preview-title" class="nav-title"></p>
            <button id="template-preview-back" class="btn btn--quiet" type="button">목록으로</button>
            <button id="template-preview-use" class="btn" type="button">이 템플릿으로 만들기</button>
          </div>
          <article id="template-preview-doc" class="panel"></article>
        </section>
      </div>
      <div class="form-actions">
        <button class="btn btn--quiet" type="button" data-template-close>닫기</button>
      </div>
    </dialog>"##
    );

    let html = render_community_app_shell(
        &state,
        &headers,
        &session,
        CommunityAppShellParams {
            module: ShellModule::Community,
            cafe_area: false,
            title: "내 문서",
            active_nav: "community-home",
            page_key: "community-home",
            help_key: Some("community-home"),
            msg_top: true,
            page_kind: None,
            body_html: &body,
            extra_defer_scripts: &[],
            page_css: &["community/community.css"],
        },
    )
    .await;
    no_store_html(StatusCode::OK, html)
}

/// Renders Community My Tasks (`GET /community/my-tasks`), mirroring `src/community/handlers/my_tasks_page.php`.
pub async fn my_tasks_page(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.read",
        "GET /my-tasks",
        true,
        false,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let can_write = can_community_write(&session.user.role);
    let add_btn = if can_write {
        r##"          <button id="my-tasks-add" class="btn btn--small" type="button" data-work-new-task aria-haspopup="dialog">
            <span class="icon" data-icon="plus"></span><span>작업 추가</span>
          </button>
"##
    } else {
        ""
    };
    let toolbar_left = if can_write {
        r##"          <button id="my-tasks-quick-add" class="btn btn--small" type="button">+ 작업 추가</button>
          <button id="my-tasks-add-sec" class="btn btn--quiet btn--small" type="button">+ 섹션 추가</button>
"##
    } else {
        ""
    };

    let body = format!(
        r##"    <div id="work-my-tasks" class="work-stack asana-work-shell">
      <header class="page-head asana-work-head">
        <div class="page-head__text">
          <h1 class="page-head__title">내 작업</h1>
          <p class="page-head__sub">나에게 맡겨진 작업과 개인 할 일을 섹션·보드·캘린더로 관리합니다.</p>
        </div>
        <div class="page-head__actions">
          <button type="button" class="btn btn--quiet btn--small" data-help-open>
            <span class="icon" data-icon="help"></span><span>사용 방법</span>
          </button>
{add_btn}        </div>
      </header>

      <div class="project-tab-bar my-tasks-tabbar" role="tablist" aria-label="내 작업 보기">
        <button class="project-tab is-active" type="button" role="tab" data-my-view="list" aria-selected="true" aria-pressed="true">목록</button>
        <button class="project-tab" type="button" role="tab" data-my-view="board" aria-selected="false" aria-pressed="false">보드</button>
        <button class="project-tab" type="button" role="tab" data-my-view="calendar" aria-selected="false" aria-pressed="false">캘린더</button>
        <button class="project-tab" type="button" role="tab" data-my-view="dashboard" aria-selected="false" aria-pressed="false">대시보드</button>
        <button class="project-tab" type="button" role="tab" data-my-view="knowledge" aria-selected="false" aria-pressed="false">지식</button>
      </div>

      <div id="my-tasks-toolbar" class="list-toolbar">
        <div class="list-toolbar__left">
{toolbar_left}        </div>
        <div class="list-toolbar__right">
          <button id="my-tasks-done" class="btn btn--quiet btn--small" type="button" aria-pressed="false">미완료만</button>
          <select id="my-tasks-sort" class="input input--small" aria-label="정렬">
            <option value="default">정렬: 기본</option>
            <option value="due:asc">마감일 빠른 순</option>
            <option value="due:desc">마감일 늦은 순</option>
            <option value="title:asc">이름 가나다순</option>
          </select>
          <select id="my-tasks-group" class="input input--small" aria-label="묶기 기준">
            <option value="personal" selected>묶기: 개인 섹션</option>
            <option value="due">묶기: 마감일</option>
            <option value="project">묶기: 프로젝트</option>
          </select>
          <input id="my-tasks-search" class="input input--small" type="search" maxlength="80" autocomplete="off" placeholder="내 작업 검색" aria-label="내 작업 검색">
        </div>
      </div>

      <p id="msg" class="msg" role="alert" aria-live="polite"></p>

      <section id="my-tasks-list" class="task-list task-list--project asana-sheet" aria-label="내 작업 목록">
        <div id="my-tasks-head" class="task-list__head task-list__head--my5" hidden></div>
        <div id="my-tasks-groups"></div>
        <ul id="my-tasks-rows" class="task-list__rows" hidden></ul>
        <p id="my-tasks-empty" class="muted" hidden></p>
      </section>
      <div id="my-tasks-board" class="db-board" hidden></div>
      <div id="my-tasks-calendar" class="panel" hidden></div>
      <div id="my-tasks-dashboard" class="panel" hidden></div>
      <div id="my-tasks-knowledge" class="panel" hidden></div>
    </div>
    <aside id="task-pane" class="task-pane" aria-label="작업 상세" hidden></aside>"##
    );

    let html = render_community_app_shell(
        &state,
        &headers,
        &session,
        CommunityAppShellParams {
            module: ShellModule::Community,
            cafe_area: false,
            title: "내 작업",
            active_nav: "community-today",
            page_key: "community-today",
            help_key: Some("community-today"),
            msg_top: true,
            page_kind: None,
            body_html: &body,
            extra_defer_scripts: &[],
            page_css: &["community/community.css"],
        },
    )
    .await;
    no_store_html(StatusCode::OK, html)
}

/// Renders Dedicated Inbox (`GET /community/inbox`).
pub async fn inbox_page(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.read",
        "GET /inbox",
        true,
        false,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let body = r##"    <div id="work-inbox" class="work-stack">
      <header class="page-head">
        <div>
          <h1 class="page-head__title">수신함</h1>
          <p class="page-head__desc">나에게 온 작업 배정, 승인 요청, 댓글 멘션과 협업 알림을 모아 봅니다.</p>
        </div>
        <div class="page-head__actions">
          <button id="inbox-archive-read" class="btn btn--quiet" type="button">이미 읽음 모두 보관</button>
        </div>
      </header>
      <div id="inbox-tabs" class="toolbar inbox-tabs" role="tablist" aria-label="수신함 탭">
        <button class="btn btn--quiet btn--small db-type is-active" type="button" role="tab" data-inbox-tab="activity" aria-selected="true">활동</button>
        <button class="btn btn--quiet btn--small db-type" type="button" role="tab" data-inbox-tab="bookmarks" aria-selected="false">북마크</button>
        <button class="btn btn--quiet btn--small db-type" type="button" role="tab" data-inbox-tab="mentions" aria-selected="false">@멘션함</button>
        <button class="btn btn--quiet btn--small db-type" type="button" role="tab" data-inbox-tab="archive" aria-selected="false">보관함</button>
      </div>
      <p id="msg" class="msg" role="alert" aria-live="polite"></p>
      <div id="inbox-root" class="panel" aria-live="polite"></div>
    </div>
    <aside id="task-pane" class="task-pane" aria-label="작업 상세" hidden></aside>"##;

    let html = render_community_app_shell(
        &state,
        &headers,
        &session,
        CommunityAppShellParams {
            module: ShellModule::Community,
            cafe_area: false,
            title: "수신함",
            active_nav: "community-inbox",
            page_key: "inbox",
            help_key: Some("community-today"),
            msg_top: true,
            page_kind: None,
            body_html: body,
            extra_defer_scripts: &[],
            page_css: &["community/community.css"],
        },
    )
    .await;
    no_store_html(StatusCode::OK, html)
}

/// Renders Community page / project / task / database shell (`GET /community/p/:id`),
/// mirroring `src/community/handlers/page_view.php` with identical HTML when unreadable/missing.
pub async fn page_view(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(id_str): AxumPath<String>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.read",
        "GET /p/{id}",
        true,
        false,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let Some(public_id) = parse_uuid_str(&id_str) else {
        return no_store_html(StatusCode::NOT_FOUND, "찾을 수 없습니다".to_string());
    };

    let mut page_kind: Option<&'static str> = None;
    let mut cafe_area = false;
    if let Ok(Some(row)) = community_page_row_nodoc(state.db.pool(), public_id, &session.user).await {
        if community_authz::decide_page_read(&session.user, &row).0 {
            cafe_area = row.space_area == "cafe" || row.pub_area.as_deref() == Some("cafe");
            if row.db_self_id.is_some() && row.db_self_purpose.is_some() {
                page_kind = Some("project");
            } else if row.database_id.is_some() && row.db_row_purpose.is_some() {
                page_kind = Some("task");
            } else {
                page_kind = Some("doc");
            }
        }
    }

    let task_full = if page_kind == Some("task") {
        r##"    <section id="task-full" class="task-pane task-pane--full" aria-label="작업">
      <div class="skeleton" aria-hidden="true"><span class="skeleton__bar skeleton__bar--head"></span><span class="skeleton__bar"></span><span class="skeleton__bar"></span><span class="skeleton__bar"></span></div>
    </section>
"##
    } else {
        ""
    };
    let db_wrap_open = if page_kind == Some("project") {
        r##"    <section id="db-wrap" class="panel" aria-labelledby="db-title">
      <div class="skeleton" aria-hidden="true"><span class="skeleton__bar skeleton__bar--head"></span><span class="skeleton__bar"></span><span class="skeleton__bar"></span><span class="skeleton__bar"></span></div>"##
    } else {
        r##"    <section id="db-wrap" class="panel" aria-labelledby="db-title" hidden>"##
    };
    let pid_esc = escape_html(&public_id.to_string());

    let body = format!(
        r##"    <nav id="page-crumb" class="crumb" aria-label="페이지 경로" hidden></nav>
{task_full}    <header class="page-head">
      <div class="page-head__text">
        <h1 id="page-title" class="page-head__title">페이지</h1>
        <p id="page-sub" class="page-head__sub"></p>
        <p id="page-state" class="page-head__sub toolbar" aria-live="polite" hidden>
          <span id="page-editors" class="badge" hidden></span>
          <span id="page-save-state" class="badge" hidden></span>
        </p>
      </div>
      <div class="page-head__actions">
        <button type="button" class="btn btn--quiet" data-help-open>
          <span class="icon" data-icon="help"></span><span>사용 방법</span>
        </button>
        <button id="page-history" class="btn btn--quiet" type="button" aria-haspopup="dialog" hidden>
          <span class="icon" data-icon="log"></span>이력
        </button>
        <details id="page-more" class="menu">
          <summary class="btn btn--quiet"><span class="icon" data-icon="chevron"></span>더보기</summary>
          <div class="menu__list">
            <button id="page-more-help" class="menu__item" type="button" data-help-open aria-haspopup="dialog" hidden>
              <span class="icon" data-icon="help"></span>사용 방법
            </button>
            <button id="page-more-history" class="menu__item" type="button" aria-haspopup="dialog" hidden>
              <span class="icon" data-icon="log"></span>이력
            </button>
            <button id="page-fav" class="menu__item" type="button" aria-pressed="false" hidden>
              <span class="icon" data-icon="star"></span><span id="page-fav-label">즐겨찾기에 넣기</span>
            </button>
            <button id="page-move" class="menu__item" type="button" hidden>
              <span class="icon" data-icon="files"></span>옮기기
            </button>
            <button id="page-export" class="menu__item" type="button" aria-haspopup="dialog" hidden>
              <span class="icon" data-icon="download"></span>내보내기
            </button>
            <button id="page-save-template" class="menu__item" type="button" aria-haspopup="dialog" hidden>
              <span class="icon" data-icon="download"></span>템플릿으로 저장
            </button>
            <button id="page-publish" class="menu__item" type="button" aria-haspopup="dialog" hidden>
              <span class="icon" data-icon="upload"></span>게시
            </button>
            <button id="page-unpublish" class="menu__item" type="button" hidden>게시 해제</button>
            <button id="page-hide" class="menu__item" type="button" hidden>숨기기</button>
            <button id="page-resolve" class="menu__item" type="button" hidden>해결됨으로 표시</button>
            <button id="page-report" class="menu__item" type="button" aria-haspopup="dialog" hidden><span class="icon" data-icon="shield"></span>신고</button>
            <button id="page-use-project" class="menu__item" type="button" hidden><span class="icon" data-icon="work"></span>프로젝트로 쓰기</button>
            <button id="page-as-project" class="menu__item" type="button" hidden><span class="icon" data-icon="work"></span>프로젝트로 보기</button>
            <hr class="menu__sep">
            <button id="page-delete" class="menu__item menu__item--danger" type="button" hidden>
              <span class="icon" data-icon="trash"></span>지우기
            </button>
          </div>
        </details>
        <button id="page-edit" class="btn" type="button" hidden>
          <span class="icon" data-icon="edit"></span>편집
        </button>
      </div>
    </header>

    <header id="project-head" class="page-head" hidden>
      <div class="page-head__text">
        <div class="toolbar">
          <span id="project-color" class="task-color task-color--lg" aria-hidden="true"></span>
          <h1 id="project-title" class="page-head__title">프로젝트</h1>
          <details id="project-menu" class="menu">
            <summary class="btn btn--icon btn--plain" aria-label="프로젝트 메뉴"><span class="icon" data-icon="chevron"></span></summary>
            <div class="menu__list">
              <button id="project-as-doc" class="menu__item" type="button"><span class="icon" data-icon="files"></span>문서로 보기</button>
              <button id="project-history" class="menu__item" type="button" aria-haspopup="dialog" hidden><span class="icon" data-icon="log"></span>이력</button>
              <button id="project-as-table" class="menu__item" type="button" hidden><span class="icon" data-icon="files"></span>표로 쓰기</button>
              <hr class="menu__sep">
              <button id="project-delete" class="menu__item menu__item--danger" type="button" hidden><span class="icon" data-icon="trash"></span>지우기</button>
            </div>
          </details>
          <button id="project-fav" class="btn btn--icon btn--plain" type="button" aria-pressed="false" aria-label="즐겨찾기에 넣기" hidden><span class="icon" data-icon="star"></span></button>
          <button id="project-status" class="btn btn--quiet btn--small" type="button" aria-haspopup="dialog" aria-label="프로젝트 상태 바꾸기 — 지금 상태 없음">
            <span id="project-status-dot" class="status-dot" aria-hidden="true"></span><span id="project-status-text">상태 없음</span>
          </button>
        </div>
        <p id="project-sub" class="page-head__sub"></p>
      </div>
      <div class="page-head__actions">
        <span id="project-members" class="task-avatars" hidden></span>
        <button id="project-document" class="btn btn--quiet" type="button" hidden>
          <span class="icon" data-icon="files"></span><span>프로젝트 문서</span>
        </button>
        <button id="project-share" class="btn btn--quiet" type="button" aria-haspopup="dialog" hidden>
          <span class="icon" data-icon="users"></span><span>공유</span>
        </button>
        <button id="project-add-task" class="btn" type="button" hidden>
          <span class="icon" data-icon="plus"></span><span>작업 추가</span>
        </button>
        <details id="project-add-task-pick" class="menu menu--picker" hidden>
          <summary class="btn btn--icon btn--quiet" aria-label="템플릿 골라 작업 추가"><span class="icon" data-icon="chevron"></span></summary>
          <div class="menu__list"></div>
        </details>
      </div>
    </header>

    <div id="page-props-summary" class="toolbar" hidden>
      <span id="page-props-line" class="muted"></span>
      <button id="page-props-toggle" class="btn btn--small btn--quiet" type="button" aria-expanded="false" aria-controls="page-props">
        <span class="icon" data-icon="chevron"></span><span id="page-props-toggle-label">속성 더보기</span>
      </button>
    </div>
    <div id="page-props" class="page-props" hidden>
      <span class="page-props__group">
        <span class="muted">상태</span>
        <button id="page-status" class="btn btn--small btn--quiet" type="button" aria-haspopup="dialog">
          <span id="page-status-badge" class="badge">없음</span>
        </button>
      </span>
      <span class="page-props__group">
        <span id="page-owner-label" class="muted">소유자</span>
        <span id="page-owner-name">…</span>
        <button id="page-handover" class="btn btn--small btn--quiet" type="button" aria-haspopup="dialog" hidden>
          <span class="icon" data-icon="users"></span>넘기기
        </button>
      </span>
      <span class="page-props__sep" aria-hidden="true"></span>
      <span class="page-props__group">
        <span class="muted">공개 범위</span>
        <span id="page-visibility" class="badge" hidden></span>
        <button id="page-visibility-edit" class="btn btn--small btn--quiet" type="button" aria-haspopup="dialog" hidden>
          <span class="icon" data-icon="shield"></span>바꾸기
        </button>
        <span id="page-share-mine" class="badge" hidden></span>
        <button id="page-share-open" class="btn btn--small btn--quiet" type="button" aria-haspopup="dialog" hidden>
          <span class="icon" data-icon="users"></span><span id="page-share-open-label">공유 보기</span>
        </button>
      </span>
      <span class="page-props__group" id="page-board-group" hidden>
        <span class="muted">게시판</span>
        <a id="page-board-link" href="#">게시판</a>
        <span id="page-board-hidden" class="badge badge--off" hidden>숨김</span>
        <span id="page-resolved-badge" class="badge" hidden>미해결</span>
        <span id="page-reads" class="badge" hidden></span>
      </span>
      <span class="page-props__group" id="page-tags-group">
        <span class="muted">태그</span>
        <span id="page-tags"></span>
        <input id="page-tag-input" type="text" maxlength="30" autocomplete="off" spellcheck="false"
               list="page-tag-options" placeholder="태그 추가" aria-label="태그 추가 — Enter 로 붙입니다" hidden>
        <datalist id="page-tag-options"></datalist>
      </span>
      <span id="page-views" class="muted" hidden></span>
    </div>

    <p id="page-anon-note" class="help" hidden>익명게시판 — 다른 사람에게 이름이 보이지 않아요. 신고가 들어오면 관리자가 확인할 수 있어요.</p>

    <p id="msg" class="msg" role="alert" aria-live="polite"></p>

    <label class="field" id="page-title-field" hidden>
      <span class="field__label">제목</span>
      <input id="page-title-input" type="text" maxlength="200" autocomplete="off" spellcheck="false" placeholder="제목" enterkeyhint="next">
    </label>

    <section id="row-props-wrap" class="panel" aria-label="속성" hidden>
      <p id="row-props-msg" class="msg" role="alert" aria-live="polite"></p>
      <dl id="row-props" class="db-props"></dl>
    </section>

    <article id="page-doc" class="page-doc" aria-live="polite"></article>

    <h2 id="page-body-head" class="task-pane__section-head page-body-head" hidden>
      <span>본문</span>
      <button id="page-done" class="btn btn--quiet btn--small" type="button" hidden>편집 마침</button>
    </h2>

    <div id="inline-toolbar" class="panel editor-toolbar" hidden role="toolbar" aria-label="블록 추가와 글자 꾸미기">
      <button id="page-add-block" class="btn btn--small btn--quiet" type="button" hidden>
        <span class="icon" data-icon="plus"></span>블록 추가
      </button>
    </div>

    <div id="page-editor" class="panel" hidden></div>

    <section id="editor-starter" class="panel editor-starter" hidden aria-labelledby="editor-starter-title">
      <p id="editor-starter-title" class="panel__title">빈 페이지입니다 — 줄마다 블록 하나로 씁니다</p>
      <p class="muted">자주 쓰는 블록은 줄 맨 앞에서 글자를 치면 바뀝니다. 나머지는 위 「블록 추가」에서 고릅니다.</p>
      <ul id="editor-starter-keys" class="editor-starter__keys"></ul>
      <div class="editor-starter__actions">
        <button id="editor-starter-apply" class="btn" type="button">
          <span class="icon" data-icon="plus"></span>기본 구성 넣기
        </button>
        <span class="muted">제목 · 목차 · 개요 · 할 일 · 메모 뼈대를 넣습니다. 글자는 고쳐 쓰면 됩니다.</span>
      </div>
    </section>

{db_wrap_open}
      <div class="toolbar db-legacy-head">
        <p id="db-title" class="nav-title">데이터베이스</p>
        <span id="db-count" class="muted"></span>
        <button id="db-add-prop" class="btn btn--quiet btn--small" type="button" hidden>
          <span class="icon" data-icon="plus"></span>속성 더하기
        </button>
      </div>
      <div class="toolbar db-viewbar" role="group" aria-label="보는 모양">
        <button class="btn btn--quiet btn--small db-type is-active" type="button" data-db-type="table" aria-pressed="true">표</button>
        <button class="btn btn--quiet btn--small db-type" type="button" data-db-type="board" aria-pressed="false">보드</button>
        <button class="btn btn--quiet btn--small db-type" type="button" data-db-type="list" aria-pressed="false">리스트</button>
        <span class="editor-toolbar__sep" aria-hidden="true"></span>
        <span id="db-saved" class="db-saved"></span>
        <form id="db-view-form" class="db-view-form" hidden>
          <input id="db-view-name" class="input" type="text" maxlength="50" autocomplete="off" placeholder="뷰 이름" aria-label="뷰 이름">
          <button class="btn btn--quiet btn--small" type="submit">뷰 저장</button>
        </form>
      </div>
      <div id="project-toolbar-slot" hidden></div>
      <div class="toolbar db-filter">
        <select id="db-f-prop" class="input" aria-label="거를 속성"></select>
        <select id="db-f-op" class="input" aria-label="조건"></select>
        <span class="db-filter__value"><input id="db-f-val" class="input" type="text" aria-label="거를 값"></span>
        <button id="db-f-apply" class="btn btn--quiet btn--small" type="button">거르기</button>
        <button id="db-f-clear" class="btn btn--quiet btn--small" type="button" hidden>거르기 풀기</button>
        <select id="db-sort" class="input" aria-label="정렬"></select>
        <select id="db-sort-dir" class="input" aria-label="정렬 방향">
          <option value="asc">오름차순</option>
          <option value="desc">내림차순</option>
        </select>
      </div>
      <p id="db-msg" class="msg" role="alert" aria-live="polite"></p>
      <div id="db-table-wrap" class="doc-table-wrap">
        <table id="db-table" class="doc-table db-table"></table>
      </div>
      <div id="db-board" class="db-board" hidden></div>
      <p id="db-board-more" class="help" hidden>옆으로 밀면 열이 더 있습니다.</p>
      <ul id="db-list" class="list db-list" hidden></ul>
      <div id="project-list" class="task-list task-list--project asana-sheet" hidden></div>
      <form id="db-add-row" class="toolbar" hidden>
        <input id="db-add-row-title" class="input" type="text" maxlength="200" autocomplete="off" placeholder="새 행 제목" aria-label="새 행 제목">
        <select id="db-add-row-template" aria-label="행 템플릿" hidden></select>
        <button id="db-add-row-template-delete" class="btn btn--small btn--quiet btn--danger" type="button" hidden>템플릿 지우기</button>
        <button class="btn btn--small" type="submit">새 행</button>
      </form>
    </section>

    <section id="page-children-wrap" hidden>
      <div class="toolbar">
        <p class="nav-title">하위 페이지</p>
        <span id="page-children-count" class="muted"></span>
        <button id="page-new-child" class="btn btn--quiet btn--small" type="button" hidden>
          <span class="icon" data-icon="plus"></span><span><span class="narrow-hide">하위 </span>페이지<span class="narrow-hide"> 만들기</span></span>
        </button>
        <button id="page-new-db" class="btn btn--quiet btn--small" type="button" hidden>
          <span class="icon" data-icon="plus"></span><span><span class="narrow-hide">하위 </span>데이터베이스<span class="narrow-hide"> 만들기</span></span>
        </button>
      </div>
      <div id="page-children" class="card-grid"></div>
      <p id="page-children-empty" class="muted" hidden>아직 하위 페이지가 없습니다.</p>
    </section>

    <section id="page-backlinks-wrap" class="panel" aria-labelledby="page-backlinks-title" hidden>
      <p id="page-backlinks-title" class="nav-title">이 페이지를 참조한 곳</p>
      <ul id="page-backlinks" class="list" aria-label="이 페이지를 참조한 곳"></ul>
    </section>

    <section id="page-comments-wrap" class="page-comments" aria-labelledby="page-comments-title" hidden>
      <div class="toolbar">
        <p id="page-comments-title" class="nav-title">댓글</p>
        <span id="page-comments-count" class="muted"></span>
      </div>
      <p id="comments-msg" class="msg" role="alert" aria-live="polite"></p>
      <ul id="page-comments" class="list" aria-label="댓글"></ul>
      <p id="page-comments-empty" class="muted" hidden>아직 댓글이 없습니다.</p>
      <form id="comment-form" class="form" hidden>
        <p id="comment-reply-to" class="help" hidden></p>
        <p id="comment-quote" class="help" hidden></p>
        <label class="field field--full">
          <span class="field__label">댓글</span>
          <textarea id="comment-input" rows="3" maxlength="2000" spellcheck="false"
                    placeholder="@아이디 로 사람을 부를 수 있습니다"></textarea>
        </label>
        <div class="form-actions">
          <button id="comment-quote-pick" class="btn btn--quiet btn--small" type="button">고른 문구 인용</button>
          <button id="comment-cancel" class="btn btn--quiet btn--small" type="button" hidden>답글·인용 그만두기</button>
          <button id="comment-submit" class="btn" type="submit">댓글 달기</button>
        </div>
      </form>
    </section>

    <dialog id="conflict-dialog" class="modal" aria-labelledby="conflict-title">
      <div class="modal__head">
        <h2 id="conflict-title" class="modal__title">다른 곳에서 수정됨</h2>
        <button class="btn btn--icon btn--plain" type="button" data-conflict-close aria-label="닫기">
          <span class="icon" data-icon="x"></span>
        </button>
      </div>
      <div class="modal__body">
        <p>이 페이지는 다른 창이나 다른 기기에서 먼저 저장되었습니다. 어떻게 할지 고르세요.</p>
        <p class="muted">「새로 고침」은 지금 서버에 있는 내용을 가져옵니다 — 이 창에서 쓴 내용은 사라집니다.
           「내 것으로 덮어쓰기」는 이 창의 내용을 새 판으로 저장합니다.</p>
      </div>
      <div class="form-actions">
        <button id="conflict-reload" class="btn btn--quiet" type="button">새로 고침</button>
        <button class="btn btn--quiet" type="button" data-conflict-close>닫기</button>
        <button id="conflict-overwrite" class="btn" type="button">내 것으로 덮어쓰기</button>
      </div>
    </dialog>

    <dialog id="delete-dialog" class="modal" aria-labelledby="delete-title">
      <div class="modal__head">
        <h2 id="delete-title" class="modal__title">페이지를 지울까요?</h2>
        <button class="btn btn--icon btn--plain" type="button" data-delete-close aria-label="닫기">
          <span class="icon" data-icon="x"></span>
        </button>
      </div>
      <div class="modal__body">
        <p>이 페이지와 하위 페이지가 목록에서 사라집니다.</p>
        <p class="muted">30일 안에는 사이드바 「내 휴지통」에서 되살릴 수 있습니다. 하위 페이지도 함께 돌아옵니다.</p>
      </div>
      <div class="form-actions">
        <button class="btn btn--quiet" type="button" data-delete-close>닫기</button>
        <button id="delete-confirm" class="btn btn--danger" type="button">지우기</button>
      </div>
    </dialog>

    <dialog id="move-dialog" class="modal" aria-labelledby="move-title">
      <div class="modal__head">
        <h2 id="move-title" class="modal__title">페이지 옮기기</h2>
        <button class="btn btn--icon btn--plain" type="button" data-move-close aria-label="닫기">
          <span class="icon" data-icon="x"></span>
        </button>
      </div>
      <div class="modal__body">
        <p class="muted">새 상위 페이지를 고르세요. 하위 페이지도 함께 따라갑니다.</p>
        <p id="move-msg" class="msg" role="alert" aria-live="polite"></p>
        <div id="move-tree" class="move-tree" role="listbox" aria-label="새 상위 페이지"></div>
      </div>
      <div class="form-actions">
        <button class="btn btn--quiet" type="button" data-move-close>닫기</button>
        <button id="move-confirm" class="btn" type="button">여기로 옮기기</button>
      </div>
    </dialog>

    <dialog id="visibility-dialog" class="modal modal--form" aria-labelledby="visibility-title">
      <div class="modal__head">
        <h2 id="visibility-title" class="modal__title">공개 범위</h2>
        <button class="btn btn--icon btn--plain" type="button" data-visibility-close aria-label="닫기">
          <span class="icon" data-icon="x"></span>
        </button>
      </div>
      <div class="modal__body">
        <div id="visibility-choices">
        <p class="muted">이 페이지를 누가 볼 수 있는지 고릅니다. 고치는 사람은 나와, 아래에서 「편집」으로 고른 사람입니다.</p>
        <p id="visibility-msg" class="msg" role="alert" aria-live="polite"></p>
        <label class="field field--full">
          <span class="field__label">
            <input type="radio" name="page-visibility" value="private" checked>
            비공개 — 나와 관리자만 봅니다
          </span>
        </label>
        <label class="field field--full">
          <span class="field__label">
            <input type="radio" name="page-visibility" value="team">
            팀 — 내 팀 사람들이 봅니다
          </span>
        </label>
        <label class="field field--full">
          <span class="field__label">
            <input type="radio" name="page-visibility" value="internal">
            사내 — 로그인한 사내 구성원이 봅니다 (손님 제외)
          </span>
        </label>
        <label class="field field--full">
          <span class="field__label">
            <input id="visibility-cascade" type="checkbox">
            하위 페이지까지 함께 (하위 페이지 전부를 같은 공개 범위로 맞춥니다)
          </span>
        </label>
        <p class="muted">하위 페이지는 상위보다 넓게 열 수 없습니다.</p>
        </div>

        <section id="share-section" aria-labelledby="share-title">
          <p id="share-title" class="field__label">사람 추가</p>
          <p id="share-msg" class="msg" role="alert" aria-live="polite"></p>
          <div id="share-add" class="toolbar">
            <input id="share-search" type="search" placeholder="아이디나 이름으로 찾기" maxlength="64"
                   autocomplete="off" spellcheck="false" aria-label="공유할 사람 찾기">
            <select id="share-level" aria-label="줄 권한">
              <option value="view">보기</option>
              <option value="edit">편집</option>
            </select>
          </div>
          <p id="share-hint" class="muted" hidden>아이디나 이름을 입력하세요</p>
          <ul id="share-candidates" class="list list--scroll" aria-label="찾은 사람" hidden></ul>
          <p id="share-count" class="muted"></p>
          <ul id="share-list" class="list" aria-label="공유한 사람"></ul>
          <p class="muted">공유는 하위 페이지에도 미칩니다. 「편집」으로 받은 사람도 지우기·옮기기·공개 범위·공유·넘기기는 못 합니다.</p>
          <p>
            <button id="share-leave" class="btn btn--quiet btn--small btn--danger" type="button" hidden>내 공유 빼기</button>
          </p>
        </section>
      </div>
      <div class="form-actions">
        <button class="btn btn--quiet" type="button" data-visibility-close>닫기</button>
        <button id="visibility-save" class="btn" type="button">바꾸기</button>
      </div>
    </dialog>

    <dialog id="handover-dialog" class="modal modal--form" aria-labelledby="handover-title">
      <div class="modal__head">
        <h2 id="handover-title" class="modal__title">소유자 넘기기</h2>
        <button class="btn btn--icon btn--plain" type="button" data-handover-close aria-label="닫기">
          <span class="icon" data-icon="x"></span>
        </button>
      </div>
      <div class="modal__body">
        <p id="handover-lead" class="muted">이 페이지와 하위 페이지가 받는 사람의 공간 맨 위로 옮겨 갑니다.</p>
        <p id="handover-msg" class="msg" role="alert" aria-live="polite"></p>
        <label class="field field--full">
          <span class="field__label">받는 사람</span>
          <input id="handover-search" type="search" placeholder="아이디나 이름으로 찾기" maxlength="64"
                 autocomplete="off" spellcheck="false">
        </label>
        <p id="handover-hint" class="muted">아이디나 이름을 입력하세요</p>
        <ul id="handover-candidates" class="list list--scroll" aria-label="받을 수 있는 사람"></ul>
        <p id="handover-picked" class="muted">받는 사람을 아직 고르지 않았습니다.</p>
        <p class="field__label">기존 소유자에게 남길 권한</p>
        <label class="field field--full">
          <span class="field__label">
            <input type="radio" name="handover-keep" value="none"> 없음 — 넘긴 뒤에는 볼 수 없습니다
          </span>
        </label>
        <label class="field field--full">
          <span class="field__label">
            <input type="radio" name="handover-keep" value="view"> 보기 — 「공유받은 페이지」에서 읽기만 합니다
          </span>
        </label>
        <label class="field field--full">
          <span class="field__label">
            <input type="radio" name="handover-keep" value="edit"> 편집 — 내용을 계속 고칠 수 있습니다
          </span>
        </label>
        <p class="muted">내용·이력·체크 기록·작성자 이름은 그대로 따라갑니다.</p>
      </div>
      <div class="form-actions">
        <button class="btn btn--quiet" type="button" data-handover-close>닫기</button>
        <button id="handover-confirm" class="btn btn--danger" type="button" disabled>넘기기</button>
      </div>
    </dialog>

    <dialog id="template-save-dialog" class="modal modal--form" aria-labelledby="template-save-title">
      <div class="modal__head">
        <h2 id="template-save-title" class="modal__title">템플릿으로 저장</h2>
        <button class="btn btn--icon btn--plain" type="button" data-template-save-close aria-label="닫기">
          <span class="icon" data-icon="x"></span>
        </button>
      </div>
      <div class="modal__body">
        <p id="template-save-msg" class="msg" role="alert" aria-live="polite"></p>
        <label class="field field--full">
          <span class="field__label">템플릿 이름</span>
          <input id="template-save-name" class="input" type="text" maxlength="60" autocomplete="off">
        </label>
        <div id="template-save-scopes"></div>
        <p class="muted">첨부 파일 · 하위 페이지 · 댓글은 담지 않습니다. 템플릿을 지워도 이미 만든 페이지는 그대로입니다.</p>
      </div>
      <div class="form-actions">
        <button class="btn btn--quiet" type="button" data-template-save-close>닫기</button>
        <button id="template-save-confirm" class="btn" type="button">저장</button>
      </div>
    </dialog>

    <dialog id="history-dialog" class="modal" aria-labelledby="history-title">
      <div class="modal__head">
        <h2 id="history-title" class="modal__title">이력</h2>
        <p id="history-meta" class="muted"></p>
        <button class="btn btn--icon btn--plain" type="button" data-history-close aria-label="닫기">
          <span class="icon" data-icon="x"></span>
        </button>
      </div>
      <div class="modal__body">
        <div class="toolbar" role="tablist" aria-label="이력 종류">
          <button id="history-tab-versions" class="btn" type="button" role="tab"
                  aria-selected="true" aria-controls="history-versions">버전</button>
          <button id="history-tab-events" class="btn btn--quiet" type="button" role="tab"
                  aria-selected="false" aria-controls="history-events">처리 이력</button>
        </div>
        <p id="history-msg" class="msg" role="alert" aria-live="polite"></p>
        <div id="history-confirm" class="notice" role="status" hidden>
          <p id="history-confirm-text" class="notice__title"></p>
          <p class="muted">지금 내용은 새 판으로 남고, 지난 판도 그대로 남습니다. 지워지는 것은 없습니다.</p>
          <p>
            <button id="history-confirm-cancel" class="btn btn--quiet" type="button">그만두기</button>
            <button id="history-confirm-ok" class="btn btn--danger" type="button">되돌리기</button>
          </p>
        </div>
        <section id="history-versions" role="tabpanel" aria-labelledby="history-tab-versions">
          <div class="table-wrap">
            <table class="files">
              <thead>
                <tr><th>판</th><th>제목</th><th>바꾼 사람</th><th>시각</th><th>블록</th><th></th></tr>
              </thead>
              <tbody id="history-versions-body"></tbody>
            </table>
          </div>
          <p id="history-versions-empty" class="muted" hidden>아직 지난 판이 없습니다.</p>
        </section>
        <section id="history-events" role="tabpanel" aria-labelledby="history-tab-events" hidden>
          <ul id="history-events-list" class="list list--scroll"></ul>
          <p id="history-events-empty" class="muted" hidden>아직 남은 기록이 없습니다.</p>
        </section>
        <section id="history-preview" hidden>
          <div class="toolbar">
            <p id="history-preview-title" class="nav-title"></p>
            <button id="history-preview-back" class="btn btn--quiet" type="button">목록으로</button>
          </div>
          <article id="history-preview-doc" class="panel"></article>
        </section>
      </div>
      <div class="form-actions">
        <button class="btn btn--quiet" type="button" data-history-close>닫기</button>
      </div>
    </dialog>

    <dialog id="block-dialog" class="modal" aria-labelledby="block-dialog-title">
      <div class="modal__head">
        <h2 id="block-dialog-title" class="modal__title">블록 추가</h2>
        <button class="btn btn--icon btn--plain" type="button" data-block-close aria-label="닫기">
          <span class="icon" data-icon="x"></span>
        </button>
      </div>
      <div class="modal__body block-picker">
        <ul id="block-list" class="list" role="listbox" aria-label="블록 종류"></ul>
        <div class="block-picker__detail">
          <p id="block-preview-name" class="panel__title"></p>
          <p id="block-desc" class="muted"></p>
          <p id="block-keys" class="block-picker__keys"></p>
          <div id="block-sample" class="block-picker__sample"></div>
        </div>
      </div>
      <div class="form-actions">
        <button class="btn btn--quiet" type="button" data-block-close>닫기</button>
        <button id="block-insert" class="btn" type="button">넣기</button>
      </div>
    </dialog>

    <dialog id="db-prop-dialog" class="modal modal--form" aria-labelledby="db-prop-title">
      <div class="modal__head">
        <h2 id="db-prop-title" class="modal__title">속성 더하기</h2>
        <button class="btn btn--icon btn--plain" type="button" data-db-prop-close aria-label="닫기">
          <span class="icon" data-icon="x"></span>
        </button>
      </div>
      <div class="modal__body form">
        <p id="db-prop-msg" class="msg" role="alert" aria-live="polite"></p>
        <label class="field field--full">
          <span class="field__label">이름</span>
          <input id="db-prop-name" type="text" maxlength="50" autocomplete="off" spellcheck="false">
        </label>
        <label id="db-prop-type-field" class="field field--full">
          <span class="field__label">종류</span>
          <select id="db-prop-type"></select>
        </label>
        <label id="db-prop-target-field" class="field field--full" hidden>
          <span class="field__label">관계 맺을 데이터베이스 (같은 공간)</span>
          <select id="db-prop-target"></select>
        </label>
        <label id="db-prop-options-field" class="field field--full" hidden>
          <span class="field__label">선택지 — 한 줄에 하나</span>
          <textarea id="db-prop-options" rows="5" spellcheck="false"></textarea>
        </label>
      </div>
      <div class="form-actions">
        <button id="db-prop-remove" class="btn btn--quiet btn--danger" type="button" hidden>지우기</button>
        <button class="btn btn--quiet" type="button" data-db-prop-close>닫기</button>
        <button id="db-prop-save" class="btn" type="button">더하기</button>
      </div>
    </dialog>

    <dialog id="atom-dialog" class="modal modal--form" aria-labelledby="atom-dialog-title">
      <div class="modal__head">
        <h2 id="atom-dialog-title" class="modal__title">블록 고치기</h2>
        <button class="btn btn--icon btn--plain" type="button" data-atom-close aria-label="닫기">
          <span class="icon" data-icon="x"></span>
        </button>
      </div>
      <div class="modal__body form">
        <p id="atom-msg" class="msg" role="alert" aria-live="polite"></p>
        <div id="atom-toggle" class="atom-pane" hidden>
          <label class="field field--full">
            <span class="field__label">제목 줄 (누르면 펼쳐진다)</span>
            <input id="atom-toggle-summary" type="text" maxlength="500" autocomplete="off" spellcheck="false">
          </label>
          <label class="field field--full">
            <span class="field__label">펼치면 보이는 내용 — 한 줄이 한 문단</span>
            <textarea id="atom-toggle-body" rows="6" spellcheck="false"></textarea>
          </label>
        </div>
        <div id="atom-table" class="atom-pane" hidden>
          <label class="field field--full">
            <span class="field__label"><input id="atom-table-hrow" type="checkbox"> 첫 행을 머리로</span>
          </label>
          <label class="field field--full">
            <span class="field__label"><input id="atom-table-hcol" type="checkbox"> 첫 열을 머리로</span>
          </label>
          <div class="doc-table-wrap">
            <table class="doc-table atom-grid"><tbody id="atom-table-grid"></tbody></table>
          </div>
          <div class="toolbar">
            <button id="atom-row-add" class="btn btn--quiet btn--small" type="button">행 더하기</button>
            <button id="atom-row-del" class="btn btn--quiet btn--small" type="button">마지막 행 빼기</button>
            <button id="atom-col-add" class="btn btn--quiet btn--small" type="button">열 더하기</button>
            <button id="atom-col-del" class="btn btn--quiet btn--small" type="button">마지막 열 빼기</button>
          </div>
          <div class="toolbar atom-merge">
            <label class="atom-merge__field">가로 <input id="atom-merge-cols" class="input" type="number" min="1" max="20" value="2"></label>
            <label class="atom-merge__field">세로 <input id="atom-merge-rows" class="input" type="number" min="1" max="20" value="1"></label>
            <button id="atom-merge" class="btn btn--quiet btn--small" type="button">고른 칸부터 합치기</button>
            <button id="atom-unmerge" class="btn btn--quiet btn--small" type="button">고른 칸 풀기</button>
          </div>
          <p class="help">합칠 칸이 비어 있어야 합칩니다. 칸을 선택하면 아래에서 글자와 서식을 고칠 수 있습니다.</p>
        </div>
        <div id="atom-columns" class="atom-pane" hidden>
          <label class="field">
            <span class="field__label">단 수</span>
            <select id="atom-columns-n"><option value="2">2단</option><option value="3">3단</option></select>
          </label>
          <div class="atom-columns">
            <label class="field"><span class="field__label">1단</span><textarea id="atom-col-0" rows="6" spellcheck="false"></textarea></label>
            <label class="field"><span class="field__label">2단</span><textarea id="atom-col-1" rows="6" spellcheck="false"></textarea></label>
            <label id="atom-col-2-field" class="field"><span class="field__label">3단</span><textarea id="atom-col-2" rows="6" spellcheck="false"></textarea></label>
          </div>
        </div>
        <div id="atom-link" class="atom-pane" hidden>
          <label class="field field--full">
            <span class="field__label">걸 페이지 찾기</span>
            <input id="atom-link-q" type="search" maxlength="200" autocomplete="off" spellcheck="false" placeholder="제목이나 본문의 낱말">
          </label>
          <p id="atom-link-chosen" class="help"></p>
          <ul id="atom-link-list" class="list" aria-label="찾은 페이지"></ul>
        </div>
        <div id="atom-embed" class="atom-pane" hidden>
          <label class="field field--full">
            <span class="field__label">주소 (https)</span>
            <input id="atom-embed-url" class="input" type="url" maxlength="2048" autocomplete="off" spellcheck="false" placeholder="https://">
          </label>
          <p id="atom-embed-hosts" class="help"></p>
          <label class="field field--full">
            <span class="field__label">설명 (선택)</span>
            <input id="atom-embed-caption" class="input" type="text" maxlength="2000" autocomplete="off">
          </label>
        </div>
        <div id="atom-file" class="atom-pane" hidden>
          <label class="field field--full">
            <span class="field__label">내 자료실 파일에서 고르기</span>
            <input id="atom-file-q" type="search" maxlength="200" autocomplete="off" spellcheck="false" placeholder="파일 이름 (비우면 맨 위 폴더)">
          </label>
          <p id="atom-file-chosen" class="help"></p>
          <ul id="atom-file-list" class="list" aria-label="고를 수 있는 파일"></ul>
          <div class="toolbar">
            <a id="atom-file-upload" class="btn btn--quiet btn--small" href="#" target="_blank" rel="noopener">자료실에 올리기</a>
            <button id="atom-file-refresh" class="btn btn--quiet btn--small" type="button">목록 새로 고침</button>
          </div>
          <p class="help">페이지를 읽는 사람이 모두 볼 수 있는 등급의 파일만 붙습니다. 좁으면 저장할 때 알려 드립니다.</p>
          <label class="field field--full">
            <span class="field__label">설명 (선택)</span>
            <input id="atom-file-caption" type="text" maxlength="500" autocomplete="off" spellcheck="false">
          </label>
          <label id="atom-image-width-field" class="field">
            <span class="field__label">그림 폭</span>
            <select id="atom-image-width">
              <option value="small">작게</option>
              <option value="normal">보통</option>
              <option value="wide">넓게</option>
              <option value="full">꽉 차게</option>
            </select>
          </label>
        </div>
      </div>
      <div class="form-actions">
        <button class="btn btn--quiet" type="button" data-atom-close>닫기</button>
        <button id="atom-commit" class="btn" type="button">넣기</button>
      </div>
    </dialog>

    <dialog id="status-dialog" class="modal modal--form" aria-labelledby="status-title">
      <div class="modal__head">
        <h2 id="status-title" class="modal__title">상태</h2>
        <button class="btn btn--icon btn--plain" type="button" data-status-close aria-label="닫기">
          <span class="icon" data-icon="x"></span>
        </button>
      </div>
      <div class="modal__body">
        <p class="muted">이 페이지가 업무라면 지금 어디까지 왔는지 고릅니다. 업무가 아니면 「없음」으로 둡니다.</p>
        <p id="status-msg" class="msg" role="alert" aria-live="polite"></p>
        <label class="field field--full">
          <span class="field__label">
            <input type="radio" name="page-status" value="" checked> 없음 — 업무가 아닙니다
          </span>
        </label>
        <label class="field field--full">
          <span class="field__label">
            <input type="radio" name="page-status" value="todo"> 할 일 — 아직 시작하지 않았습니다
          </span>
        </label>
        <label class="field field--full">
          <span class="field__label">
            <input type="radio" name="page-status" value="doing"> 진행 — 하고 있습니다
          </span>
        </label>
        <label class="field field--full">
          <span class="field__label">
            <input type="radio" name="page-status" value="review"> 검토 — 다 하고 확인을 기다립니다
          </span>
        </label>
        <label class="field field--full">
          <span class="field__label">
            <input type="radio" name="page-status" value="done"> 완료 — 끝났습니다
          </span>
        </label>
        <label class="field field--full">
          <span class="field__label">
            <input type="radio" name="page-status" value="hold"> 보류 — 멈춰 두었습니다
          </span>
        </label>
      </div>
      <div class="form-actions">
        <button class="btn btn--quiet" type="button" data-status-close>닫기</button>
        <button id="status-save" class="btn" type="button">바꾸기</button>
      </div>
    </dialog>

    <dialog id="publish-dialog" class="modal modal--form" aria-labelledby="publish-title">
      <div class="modal__head">
        <h2 id="publish-title" class="modal__title">게시판에 게시</h2>
        <button class="btn btn--icon btn--plain" type="button" data-publish-close aria-label="닫기">
          <span class="icon" data-icon="x"></span>
        </button>
      </div>
      <div class="modal__body">
        <p class="muted">이 페이지를 고른 게시판 목록에 겁니다. 원본은 내 공간에 그대로 있고, 고치면 게시판에도 그대로 보입니다.
           게시하는 동안은 그 게시판을 볼 수 있는 사람이 이 페이지를 봅니다. 하위 페이지는 따라가지 않습니다.</p>
        <p id="publish-msg" class="msg" role="alert" aria-live="polite"></p>
        <div id="publish-choices"></div>
        <p id="publish-empty" class="muted" hidden>글을 쓸 수 있는 게시판이 없습니다.</p>
      </div>
      <div class="form-actions">
        <button class="btn btn--quiet" type="button" data-publish-close>닫기</button>
        <button id="publish-save" class="btn" type="button" disabled>게시</button>
      </div>
    </dialog>

    <aside id="task-pane" class="task-pane" aria-label="작업 상세" hidden></aside>

    <dialog id="project-status-dialog" class="modal modal--form" aria-labelledby="project-status-title">
      <div class="modal__head">
        <h2 id="project-status-title" class="modal__title">프로젝트 상태</h2>
        <button class="btn btn--icon btn--plain" type="button" data-project-status-close aria-label="닫기"><span class="icon" data-icon="x"></span></button>
      </div>
      <form id="project-status-form" class="modal__body form" method="dialog">
        <fieldset class="field field--full">
          <legend class="field__label">지금 상태</legend>
          <label><input type="radio" name="project-status" value="on_track" required> <span class="status-dot status-dot--on_track" aria-hidden="true"></span> 순조로움</label>
          <label><input type="radio" name="project-status" value="at_risk"> <span class="status-dot status-dot--at_risk" aria-hidden="true"></span> 위험</label>
          <label><input type="radio" name="project-status" value="off_track"> <span class="status-dot status-dot--off_track" aria-hidden="true"></span> 늦어짐</label>
          <label><input type="radio" name="project-status" value="on_hold"> <span class="status-dot status-dot--on_hold" aria-hidden="true"></span> 보류</label>
          <label><input type="radio" name="project-status" value="complete"> <span class="status-dot status-dot--complete" aria-hidden="true"></span> 완료</label>
        </fieldset>
        <label class="field field--full">
          <span class="field__label">이번에 무엇이 바뀌었나요? (선택 · 280자까지)</span>
          <textarea id="project-status-note" rows="3" maxlength="280" spellcheck="false"></textarea>
        </label>
        <p class="help">남긴 상태는 고치거나 지울 수 없어요 — 바뀌면 새 상태를 남기세요.</p>
        <ul id="project-status-history" class="list" aria-label="지난 상태" hidden></ul>
      </form>
      <div class="form-actions">
        <p id="project-status-msg" class="msg" role="alert" aria-live="polite"></p>
        <button class="btn btn--quiet" type="button" data-project-status-close>닫기</button>
        <button id="project-status-save" class="btn" type="submit" form="project-status-form">상태 남기기</button>
      </div>
    </dialog>

    <span id="page-meta" hidden data-page-id="{pid_esc}"></span>"##
    );

    let html = render_community_app_shell(
        &state,
        &headers,
        &session,
        CommunityAppShellParams {
            module: ShellModule::Community,
            cafe_area,
            title: "페이지",
            active_nav: "community-page",
            page_key: "community-page",
            help_key: Some("community-page"),
            msg_top: true,
            page_kind,
            body_html: &body,
            extra_defer_scripts: &[],
            page_css: &["community/community.css"],
        },
    )
    .await;

    let mut resp = no_store_html(StatusCode::OK, html);
    if let Ok(Some(csp)) = community_embed_csp_header(state.db.pool(), true).await {
        if let Ok(hv) = HeaderValue::from_str(&csp) {
            resp.headers_mut().insert(CONTENT_SECURITY_POLICY, hv);
        }
    }
    resp
}

/// Renders a self-contained printable page view (`GET /community/p/:id/print`) with strict static CSP.
pub async fn page_print(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(id_str): AxumPath<String>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.read",
        "GET /p/{id}/print",
        true,
        false,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let Some(public_id) = parse_uuid_str(&id_str) else {
        return no_store_html(StatusCode::NOT_FOUND, "페이지를 찾을 수 없습니다.".to_string());
    };

    let mut row = match community_page_row(state.db.pool(), public_id, &session.user).await {
        Ok(Some(r)) => r,
        Ok(None) => {
            return no_store_html(StatusCode::NOT_FOUND, "페이지를 찾을 수 없습니다.".to_string())
        }
        Err(_) => return no_store_html(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류".to_string()),
    };

    let (ok, reason) = community_authz::decide_page_export(&session.user, &row);
    if !ok {
        audit_community(
            &state,
            &ctx,
            Some(&session.user),
            "page.export",
            Some("page"),
            Some(row.id),
            Some(&row.title),
            "deny",
            Some(reason),
            Some(&json!({ "public_id": public_id.to_string(), "format": "print" })),
            "페이지 인쇄 거부",
        )
        .await;
        return no_store_html(StatusCode::NOT_FOUND, "페이지를 찾을 수 없습니다.".to_string());
    }

    if community_page_is_anon(&row) {
        community_mask_anon_page(&mut row, &session.user);
    }

    let perms = match load_user_permissions(state.db.pool(), &session.user.role).await {
        Ok(p) => p,
        Err(_) => return no_store_html(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류".to_string()),
    };
    let render_ctx = match build_doc_render_ctx(&state, &row, &session.user, &perms, true).await {
        Ok(c) => c,
        Err(_) => return no_store_html(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류".to_string()),
    };

    let empty = doc::empty_doc();
    let doc_val = row.doc.as_ref().unwrap_or(&empty);
    let body_html = render_doc_html(doc_val, &render_ctx);
    let export_css = asset_url(&state.config.public_assets_dir, "community/doc-export.css");
    let print_js = asset_url(&state.config.public_assets_dir, "community/print.js");

    let author_label = row
        .author_display_name
        .as_deref()
        .or(row.author_username.as_deref())
        .unwrap_or("익명");

    let full_html = format!(
        r##"<!doctype html>
<html lang="ko">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width, initial-scale=1">
  <title>{title} — 인쇄</title>
  <link rel="stylesheet" href="{export_css}">
  <script defer src="{print_js}"></script>
</head>
<body class="doc-print" data-font="{font}">
  <div class="doc-print-bar">
    <button type="button" id="doc-print-btn">인쇄 · PDF 저장</button>
    <a href="/community/p/{pid}">돌아가기</a>
  </div>
  <article class="doc-export">
    <header class="doc-export__head">
      <h1>{title}</h1>
      <p class="doc-export__meta">{space} · 작성 {author} · 판 {ver}</p>
    </header>
    <div class="doc-export__body">{body_html}</div>
  </article>
</body>
</html>"##,
        title = escape_html(&row.title),
        font = escape_html(&row.font),
        pid = escape_html(&row.public_id.to_string()),
        space = escape_html(&row.space_name),
        author = escape_html(author_label),
        ver = row.doc_version,
    );

    if full_html.len() > MAX_EXPORT_BYTES {
        return no_store_html(
            StatusCode::PAYLOAD_TOO_LARGE,
            "내보내기 크기 제한(20MB)을 넘었습니다.".to_string(),
        );
    }

    audit_community(
        &state,
        &ctx,
        Some(&session.user),
        "page.export",
        Some("page"),
        Some(row.id),
        Some(&row.title),
        "allow",
        None,
        Some(&json!({ "public_id": public_id.to_string(), "format": "print", "granted_by": reason })),
        "페이지 인쇄",
    )
    .await;

    let mut resp = (
        StatusCode::OK,
        [(
            axum::http::header::CONTENT_TYPE,
            "text/html; charset=utf-8",
        )],
        full_html,
    )
        .into_response();
    let h = resp.headers_mut();
    h.insert(CONTENT_SECURITY_POLICY, HeaderValue::from_static(PRINT_CSP));
    h.insert(REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    h.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert(X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    h.insert(X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    resp
}

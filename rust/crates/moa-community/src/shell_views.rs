use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;

use axum::extract::{Extension, Path as AxumPath, State};
use axum::http::header::{
    HeaderMap, HeaderValue, CACHE_CONTROL, CONTENT_SECURITY_POLICY, REFERRER_POLICY,
    X_CONTENT_TYPE_OPTIONS, X_FRAME_OPTIONS,
};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde_json::{json, Value};
use uuid::Uuid;

use moa_core::authz::{can_admin, can_community_write, can_manage_users, PermissionSpec};
use moa_core::security::csrf_token;
use moa_core::RequestContext;
use moa_db::auth::SessionUser;
use moa_web::assets::{asset_url, load_apps};
use moa_web::html::{escape_html, DesignPrefs};
use moa_web::shell::{
    render_changelog_dialog, render_design_dialog, render_icon_templates, render_moa_icon,
    render_moa_wordmark, render_shell_tools_for_app,
};

use crate::context::{
    audit_community, no_store_html, parse_design_prefs, parse_uuid_str, redirect_permanent,
    require_community, sidebar_collapsed, to_page_user, CommunityState,
};
use crate::shared_sql::{
    community_attachment_titles, community_authz, community_embed_csp_header,
    community_embed_hosts_allowed, community_file_titles, community_link_titles,
    community_mask_anon_page, community_mention_labels, community_page_is_anon,
    community_page_row, community_page_row_nodoc, community_palette_css_version, doc,
    load_user_permissions, AttachmentInfo, FileTitleInfo, LinkTitleRow, PageRow,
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

fn community_help_content(key: &str) -> (&'static str, Vec<(&'static str, Vec<&'static str>)>) {
    match key {
        "community-today" => (
            "업무 홈 · 내 작업 · 포트폴리오",
            vec![
                (
                    "내 작업",
                    vec![
                        "나에게 맡겨진 작업과, 맡긴 사람이 없는 내 작업 중 상태나 기한이 있는 것을 기한으로 묶어 보여 줍니다 — 지난 기한 · 오늘 · 이번 주 · 나중에 · 기한 없음.",
                        "줄 맨 앞 동그라미를 누르면 완료, 다시 누르면 할 일로 돌아갑니다. 「끝난 작업 보기」로 끝낸 작업을 다시 볼 수 있습니다.",
                        "「오늘」과 「기한 없음」 끝의 「＋ 작업 추가」에서 바로 적고 Enter 를 누르면 저장하고 다음 줄로 갑니다. 프로젝트 없이 적은 작업은 나만 보는 「내 할 일」에 모입니다.",
                        "지금 볼 수 없는 작업은 나에게 맡겨져 있어도 목록에 나오지 않습니다.",
                    ],
                ),
                (
                    "업무 홈과 포트폴리오",
                    vec![
                        "업무 홈은 내 작업 요약(지난 기한 · 오늘 · 이번 주), 내 프로젝트의 진행률, 아직 읽지 않은 공지 한 줄을 보여 줍니다.",
                        "포트폴리오는 팀 공간에 두고 팀이 함께 보는 프로젝트 묶음입니다. 내가 볼 수 있는 프로젝트와 작업만 보이고, 진행률도 내가 볼 수 있는 작업만 세어 사람마다 숫자가 다를 수 있습니다.",
                    ],
                ),
            ],
        ),
        "community-page" => (
            "페이지",
            vec![
                (
                    "프로젝트 화면",
                    vec![
                        "프로젝트는 섹션으로 묶인 작업 목록과 보드 · 타임라인 · 달력 보기로 보입니다. 섹션 끝 「＋ 작업 추가」에서 바로 적고, 「＋ 섹션 추가」로 섹션을 더합니다.",
                        "작업을 누르면 목록은 그대로 두고 오른쪽 칸에 상세가 열립니다. 하위 작업이 있으면 줄 앞 ▸ 로 펼칩니다.",
                    ],
                ),
                (
                    "읽기와 편집",
                    vec![
                        "처음에는 읽기 모드입니다. 오른쪽 위 「편집」을 누르면 고칠 수 있고, 「편집 끝」을 누르면 다시 읽기 모드가 됩니다.",
                        "적는 동안 자동으로 저장됩니다. 오른쪽 위에 「저장 중」·「저장됨」이 잠깐 나옵니다.",
                        "로그인이 끊겨도 쓰던 글은 이 브라우저에 7일까지 암호화해 남습니다. 로그아웃하면 지워집니다.",
                    ],
                ),
                (
                    "내보내기 · 인쇄",
                    vec![
                        "「더보기 → 내보내기」에서 Markdown·HTML 파일을 받거나 인쇄 화면을 엽니다. 인쇄에서 「PDF로 저장」도 선택할 수 있습니다.",
                        "한 번에 200개 문서·20MB까지입니다. 한도를 넘으면 하위 페이지를 나누어 내보내 주세요.",
                    ],
                ),
            ],
        ),
        _ => (
            "업무 문서 활용하기",
            vec![
                (
                    "무엇부터 시작할까요?",
                    vec![
                        "소식이나 질문은 게시판에서 나누세요. 첫 화면의 게시판 이름을 누르면 해당 게시판으로 이동합니다.",
                        "회의 메모·업무 방법·인수인계는 왼쪽 「＋ 새로 만들기」 → 「문서」(또는 화면 위 「새 페이지」)로 작성하세요.",
                        "업무 문서에 담당자·기한·상태를 정하면 왼쪽 「내 작업」에서 다시 확인할 수 있습니다. 파일 원본은 자료실에 보관하고 문서에 링크와 설명을 함께 남겨 보세요.",
                    ],
                ),
                (
                    "즐겨찾기 · 최근",
                    vec![
                        "왼쪽 「즐겨찾기」에는 내가 즐겨찾기에 넣은 페이지가, 그 아래 「최근」에는 최근에 연 페이지 5개가 보입니다.",
                        "지금 볼 수 있는 페이지만 나옵니다. 볼 수 없게 된 페이지는 저절로 빠집니다.",
                    ],
                ),
            ],
        ),
    }
}

fn render_community_help_dialog(help_key: &str) -> String {
    let (title, sections) = community_help_content(help_key);
    let mut body = String::new();
    for (h, items) in sections {
        let _ = write!(
            body,
            r##"<h3 class="help-dialog__title">{}</h3><ul class="help-dialog__list">"##,
            escape_html(h)
        );
        for item in items {
            let _ = write!(body, "<li>{}</li>", escape_html(item));
        }
        body.push_str("</ul>");
    }
    format!(
        r##"<dialog id="help-dialog" class="modal help-dialog" aria-labelledby="help-title">
  <div class="modal__head">
    <h2 id="help-title" class="modal__title">{}</h2>
    <button class="btn btn--icon btn--plain" type="button" data-help-close aria-label="닫기"><span class="icon" data-icon="x"></span></button>
  </div>
  <div class="modal__body">{body}</div>
  <div class="modal__foot"><button class="btn btn--quiet" type="button" data-help-close>닫기</button></div>
</dialog>"##,
        escape_html(title)
    )
}

fn render_document_trash_dialogs() -> &'static str {
    r##"<dialog id="document-trash-dialog" class="modal modal--form" aria-labelledby="document-trash-title">
  <div class="modal__head"><h2 id="document-trash-title" class="modal__title">휴지통으로 옮기기</h2></div>
  <div class="modal__body">
    <p id="document-trash-lead"></p>
    <ul id="document-trash-items"></ul>
    <p class="help">선택한 문서의 하위 문서도 함께 이동합니다. 30일 동안 휴지통에서 복원할 수 있습니다.</p>
    <p id="document-trash-msg" class="notice" role="status"></p>
  </div>
  <div class="modal__foot">
    <button type="button" class="btn btn--quiet" id="document-trash-cancel">취소</button>
    <button type="button" class="btn" id="document-trash-confirm">휴지통으로 옮기기</button>
  </div>
</dialog>
<dialog id="document-trash-results" class="modal modal--form" aria-label="문서 휴지통 진행">
  <section id="document-trash-panel" hidden>
    <div class="modal__head"><h2 id="document-trash-progress-title" class="modal__title" tabindex="-1"></h2></div>
    <div class="modal__body">
      <table class="upload-status"><thead><tr><th>문서</th><th>결과</th></tr></thead><tbody id="document-trash-body"></tbody></table>
      <div id="document-trash-stop" hidden>
        <p id="document-trash-stop-text" role="status"></p>
        <a id="document-trash-login" target="_blank" rel="noopener" href="/tbox/login" hidden>로그인 화면 열기</a>
        <button class="btn" id="document-trash-resume" type="button">이어서 하기</button>
      </div>
      <p id="document-trash-summary" role="status"></p>
    </div>
    <div class="modal__foot">
      <button class="btn btn--quiet" id="document-trash-undo" type="button" hidden>되돌리기</button>
      <button class="btn btn--quiet" id="document-trash-close" type="button">닫기</button>
    </div>
  </section>
</dialog>"##
}

fn render_usage_guide_root(state: &CommunityState) -> String {
    let css = asset_url(&state.config.public_assets_dir, "usage-guide.css");
    let js = asset_url(&state.config.public_assets_dir, "usage-guide.js");
    format!(
        r##"<link rel="stylesheet" href="{css}">
<div id="usage-guide-root" data-base="/community" data-app-base="/tbox">
  <button class="usage-guide-launch" type="button" data-usage-guide-open aria-label="사용 안내 열기">? <span>사용 안내</span></button>
  <p class="usage-guide-notice" id="usage-guide-notice" role="status" hidden></p>
</div>
<script defer src="{js}"></script>"##
    )
}

fn render_messenger_fragment(state: &CommunityState, session: &SessionUser) -> String {
    if can_community_write(&session.user.role) && !session.acting {
        let ma = asset_url(&state.config.public_assets_dir, "member-ai.js");
        let ms = asset_url(&state.config.public_assets_dir, "member-assist.js");
        let mj = asset_url(&state.config.public_assets_dir, "messenger.js");
        let settings_link = if can_manage_users(&session.user.role) {
            r##"<a href="/tbox/users#member-ai-settings">AI 연결 설정 ↗</a>"##
        } else {
            ""
        };
        let assist_settings = if can_manage_users(&session.user.role) {
            r##"<a id="assist-settings" class="moa-assist-settings" href="/tbox/users#member-ai-settings">Gemini 사용·이미지 생성 설정 ↗</a>"##
        } else {
            ""
        };
        format!(
            r##"<dialog id="messenger-window" class="floating" aria-labelledby="messenger-window-title" data-view="list">
  <div class="modal__head">
    <button type="button" id="messenger-back" class="btn btn--quiet btn--small" hidden>‹ 목록</button>
    <h2 id="messenger-window-title" class="modal__title"><span id="messenger-move-handle" class="messenger-move-handle" tabindex="0" role="button" aria-label="메신저 창 이동" aria-describedby="messenger-move-help">메신저</span></h2>
    <button type="button" id="messenger-position-reset" class="btn btn--quiet btn--small" aria-label="메신저 창을 기본 위치와 크기로">기본</button>
    <button type="button" class="btn btn--quiet btn--small messenger-help" data-usage-guide-open aria-label="메신저 사용 안내">?</button>
    <a class="btn btn--quiet btn--small" href="/tbox/messages">크게 보기</a>
    <button type="button" class="btn btn--icon btn--plain" data-messenger-close aria-label="닫기"><svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M6 6l12 12M18 6 6 18"/></svg></button>
  </div>
  <span id="messenger-move-help" class="sr-only">창 제목을 끌거나 방향키로 이동하세요. Shift와 방향키를 함께 누르면 크게 이동합니다.</span>
  <span id="messenger-resize-help" class="sr-only">창 테두리를 끌거나 손잡이에서 방향키로 크기를 조절하세요. Shift와 방향키는 크게 조절합니다. 휴대폰에서는 위쪽 손잡이로 높이를 조절합니다.</span>
  <p id="messenger-window-status" role="status" aria-live="polite"></p>
  <div class="moa-messenger">
    <aside class="moa-people" aria-label="대화 상대">
      <button id="message-ai" class="moa-person moa-person--ai" type="button" aria-pressed="false">
        <span class="moa-avatar moa-ai-spark" aria-hidden="true">✦</span><span>모아 AI <b class="moa-ai-badge">AI</b></span><small>회사 공용 AI · 내 대화는 나만 봐요</small>
      </button>
      <label class="field"><span>동료 · 1:1 대화</span><input type="search" id="message-search" placeholder="이름 또는 아이디" maxlength="64"></label>
      <div id="message-people"></div>
    </aside>
    <section class="moa-conversation" aria-label="대화">
      <header>
        <div class="moa-chat-heading"><div><h3 id="message-peer-name">대화 상대를 선택하세요</h3><p id="message-peer-meta" class="moa-muted">대화 상대를 골라 주세요.</p></div><button id="message-ai-new" type="button" class="btn btn--quiet btn--small" hidden>＋ 새 대화</button></div>
        <div id="message-ai-tools" class="moa-ai-tools" hidden><label><span class="sr-only">내 AI 대화 기록</span><select id="message-ai-threads" aria-label="내 AI 대화 기록"><option value="0">새 대화</option></select></label><span id="message-ai-remaining"></span></div>
      </header>
      <details id="message-ai-notice" class="moa-ai-notice" hidden><summary>Google 전송 · 개인정보·기밀 주의</summary><div id="message-ai-notice-details"><p>AI에게 보낸 내용과 최근 AI 대화가 Google로 전송됩니다. 무료 API에는 개인정보·기밀을 입력하지 마세요.</p>{settings_link}</div></details>
      <button class="btn btn--quiet" id="message-older" type="button" hidden>이전 대화 불러오기</button>
      <div id="message-list" class="moa-message-list" role="log" aria-label="메시지" aria-live="polite"></div>
    </section>
  </div>
  <div id="message-assist-toolbar" class="moa-compose-tools" hidden><button id="message-assist" type="button" class="btn btn--quiet btn--small" aria-haspopup="dialog">✦ AI 도구</button><span>문장 다듬기 · 맞춤법 · 번역 · 이미지</span><button id="message-assist-undo" type="button" class="btn btn--quiet btn--small" hidden>적용 전으로</button></div>
  <form id="message-form" class="moa-compose"><div id="message-attachment" class="moa-attachment-draft" hidden><img id="message-attachment-image" alt="보낼 AI 이미지"><div><strong>AI 이미지 첨부</strong><small>보내기를 누르면 상대에게 전달됩니다.</small></div><button id="message-attachment-remove" type="button" class="btn btn--quiet btn--small">첨부 취소</button></div><label class="field"><span class="sr-only">메시지</span><textarea id="message-text" rows="2" placeholder="메시지를 입력하세요. Enter로 전송, Shift+Enter로 줄바꿈" required disabled></textarea></label><button type="button" class="btn btn--quiet" data-messenger-close>닫기</button><button id="message-send" class="btn" type="submit" disabled>보내기 ↑</button></form>
</dialog>
<dialog id="message-assist-dialog" data-pc-user="{uid}" class="moa-assist-dialog" aria-labelledby="assist-title">
  <header class="moa-assist-head modal__head"><div><p class="moa-kicker">모아 AI 로 다듬기</p><h2 id="assist-title">말이 조금 더 잘 전해지도록</h2><p id="assist-recipient" class="moa-muted"></p></div><button id="assist-close" type="button" class="btn btn--icon btn--plain" aria-label="닫기"><svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M6 6l12 12M18 6 6 18"/></svg></button></header>
  <div class="moa-assist-body">
    <div class="moa-assist-providers" role="group" aria-label="AI 사용 방법 선택">
      <button type="button" data-assist-provider="gemini" aria-pressed="true"><strong>모아 AI · 기본</strong><small>Gemini · 모아에서 바로 처리</small></button>
      <button type="button" data-assist-provider="local" aria-pressed="false"><strong>GPT · 내 ChatGPT</strong><small>내 구독 · Windows PC 연결</small></button>
      <button type="button" data-assist-provider="web" aria-pressed="false"><strong>ChatGPT 웹</strong><small>새 창에서 직접 작업</small></button>
    </div>
    <div class="moa-assist-actions" role="group" aria-label="AI 도구 선택">
      <button type="button" data-assist-action="polish" aria-pressed="true"><b aria-hidden="true">✎</b><strong>문장 다듬기</strong><small>자연스럽고 정중하게</small></button>
      <button type="button" data-assist-action="spelling" aria-pressed="false"><b aria-hidden="true">✓</b><strong>맞춤법</strong><small>오탈자·띄어쓰기 확인</small></button>
      <button type="button" data-assist-action="translate" aria-pressed="false"><b aria-hidden="true">A↔가</b><strong>번역</strong><small>읽기도, 답장도 편하게</small></button>
      <button type="button" data-assist-action="image" aria-pressed="false"><b aria-hidden="true">▧</b><strong>이미지 만들기</strong><small>설명을 그림으로 · 유료</small></button>
    </div>
    <div class="moa-assist-options">
      <label id="assist-language-field" class="field" hidden><span>번역할 언어</span><select id="assist-language"><option value="en">영어</option><option value="ko">한국어</option><option value="ja">일본어</option><option value="zh">중국어</option><option value="vi">베트남어</option><option value="es">스페인어</option></select></label>
      <label id="assist-aspect-field" class="field" hidden><span>이미지 비율</span><select id="assist-aspect"><option value="1:1">정사각형</option><option value="16:9">가로로 넓게</option><option value="9:16">세로로 길게</option></select></label>
      <label id="assist-history-field" class="field"><span>이 대화에서 내가 쓴 Gemini 도구</span><select id="assist-history"><option value="">최근 결과 다시 보기</option></select></label>
    </div>
    <label class="field"><span id="assist-input-label">다듬을 문장</span><textarea id="assist-input" rows="4" aria-describedby="assist-input-count" placeholder="동료에게 전하고 싶은 내용을 적어 주세요."></textarea></label>
    <div class="moa-assist-run"><small id="assist-input-count" class="moa-muted">0 / 4,000자</small><button id="assist-restore-input" type="button" class="btn btn--quiet btn--small">처음 원문으로</button></div>
    <p id="assist-source-note" class="moa-muted" hidden>선택한 메시지만 번역합니다. 결과는 나에게만 보입니다.</p>
    <p id="assist-disclosure" class="moa-assist-disclosure">위 내용만 Google AI로 보냅니다. 무료 API에는 개인정보·기밀을 입력하지 마세요.</p>
    <div id="assist-gemini-run" class="moa-assist-run"><button type="button" id="assist-run" class="btn btn--quiet" disabled>문장 다듬기</button><span id="assist-quota" class="moa-muted"></span></div>
    <p id="assist-status" role="status" aria-live="polite"></p>
    {assist_settings}
    <section id="assist-result" class="moa-assist-result" aria-label="AI 결과 미리보기" hidden>
      <div class="moa-assist-result-head"><h3>보내기 전에 확인해 주세요.</h3><span>나에게만 보이는 미리보기</span></div>
      <p id="assist-result-origin" class="moa-muted"></p>
      <label id="assist-text-result" class="field"><span class="sr-only">AI가 제안한 문장</span><textarea id="assist-output" rows="5" readonly></textarea></label>
      <img id="assist-image" alt="AI로 만든 이미지 미리보기" hidden>
      <div class="moa-assist-result-actions"><button type="button" id="assist-apply" class="btn btn--quiet">작성란에 넣기</button><button type="button" id="assist-copy" class="btn btn--quiet">결과 복사</button></div>
    </section>
  </div>
  <form method="dialog" class="modal__foot"><button type="submit" class="btn btn--quiet">닫기</button></form>
</dialog>
<script defer src="{ma}"></script>
<script defer src="{ms}"></script>
<script type="module" src="{mj}"></script>"##,
            uid = session.user.id
        )
    } else {
        let js = asset_url(&state.config.public_assets_dir, "messenger-access.js");
        format!(
            r##"<dialog id="messenger-unavailable" class="modal modal--form" aria-labelledby="messenger-unavailable-title" data-path="/tbox/messages">
  <div class="modal__head"><h2 class="modal__title" id="messenger-unavailable-title">메신저 이용 안내</h2></div>
  <div class="modal__body"><p>메신저는 동료와 1:1로 대화하는 기능입니다.</p><p>현재 계정 또는 역할로 보기 상태에서는 이용할 수 없습니다.</p></div>
  <form method="dialog" class="modal__foot"><button class="btn" autofocus>확인</button></form>
</dialog>
<script defer src="{js}"></script>"##
        )
    }
}

struct CommunityShellParams<'a> {
    title: &'a str,
    active_nav: &'a str,
    help_key: &'a str,
    area: &'a str,
    page_kind: Option<&'a str>,
    body_html: &'a str,
    extra_scripts: &'a [&'a str],
    extra_css: &'a [&'a str],
}

async fn render_community_shell(
    state: &CommunityState,
    headers: &HeaderMap,
    session: &SessionUser,
    params: CommunityShellParams<'_>,
) -> String {
    let prefs: DesignPrefs = parse_design_prefs(headers, session.user.high_contrast);
    let collapsed = sidebar_collapsed(headers);
    let page_user = to_page_user(&session.user);
    let csrf = csrf_token(&session.session_id, &state.config.app_secret);

    let app_css = asset_url(&state.config.public_assets_dir, "app.css");
    let comm_css = asset_url(&state.config.public_assets_dir, "community/community.css");
    let palette_ver = community_palette_css_version(state.db.pool())
        .await
        .unwrap_or_else(|_| "0".to_string());
    let palette_href = format!("/community/palette.css?v={palette_ver}");

    let mut extra_css_links = String::new();
    for rel in params.extra_css {
        let u = asset_url(&state.config.public_assets_dir, rel);
        let _ = writeln!(extra_css_links, r##"  <link rel="stylesheet" href="{u}">"##);
    }

    let app_js = asset_url(&state.config.public_assets_dir, "app.js");
    let mut extra_script_tags = String::new();
    for rel in params.extra_scripts {
        let u = asset_url(&state.config.public_assets_dir, rel);
        let _ = writeln!(extra_script_tags, r##"  <script defer src="{u}"></script>"##);
    }

    let apps = load_apps(&state.config.repo_root);
    let mut rail_links = String::new();
    let mut mobile_links = String::new();
    for app in &apps {
        let active_attr = if app.key == "community" {
            r#" aria-current="page""#
        } else {
            ""
        };
        let path_esc = escape_html(&app.path);
        let name_esc = escape_html(&app.name);
        let desc_esc = escape_html(&app.desc);
        let icon_svg = render_moa_icon(&app.icon);
        let _ = write!(
            rail_links,
            r##"<a class="app-rail__item" href="{path_esc}" title="{name_esc} — {desc_esc}"{active_attr}>{icon_svg}<span class="app-rail__label">{name_esc}</span></a>"##
        );
        let _ = write!(
            mobile_links,
            r##"<a class="mobile-app-menu__item" href="{path_esc}"{active_attr}><span>{name_esc}</span><small>{desc_esc}</small></a>"##
        );
    }

    let shell_tools = render_shell_tools_for_app(
        &page_user,
        params.active_nav,
        "community",
        session.acting,
        &state.config.repo_root,
    );
    let design_dialog = render_design_dialog(&prefs);
    let help_dialog = render_community_help_dialog(params.help_key);
    let changelog_dialog =
        render_changelog_dialog(&state.config.repo_root, can_admin(&session.user.role));
    let icon_templates = render_icon_templates();
    let trash_dialogs = render_document_trash_dialogs();
    let usage_guide = render_usage_guide_root(state);
    let messenger = render_messenger_fragment(state, session);

    let act_home = if params.active_nav == "work-home" {
        r#" aria-current="page""#
    } else {
        ""
    };
    let act_tasks = if params.active_nav == "my-tasks" {
        r#" aria-current="page""#
    } else {
        ""
    };
    let act_ws = if params.active_nav == "workspace" {
        r#" aria-current="page""#
    } else {
        ""
    };
    let act_sug = if params.active_nav == "suggestions" {
        r#" aria-current="page""#
    } else {
        ""
    };
    let collapsed_attr = if collapsed {
        r#" data-sidebar-collapsed="1""#
    } else {
        ""
    };
    let kind_attr = params
        .page_kind
        .map(|k| format!(r#" data-page-kind="{}""#, escape_html(k)))
        .unwrap_or_default();
    let can_write_attr = if can_community_write(&session.user.role) {
        "1"
    } else {
        "0"
    };

    format!(
        r##"<!doctype html>
<html lang="ko" data-theme="{}" data-theme-explicit="{}" data-contrast="{}" data-wordmark="{}" data-motion="{}"{collapsed_attr}>
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width, initial-scale=1">
  <title>{} — 모아 업무</title>
  <meta name="csrf-token" content="{}">
  <link rel="stylesheet" href="{app_css}">
  <link rel="stylesheet" href="{palette_href}">
  <link rel="stylesheet" href="{comm_css}">
{extra_css_links}
  <script defer src="{app_js}"></script>
{extra_script_tags}
</head>
<body class="community-body" data-app="community" data-area="{}" data-help-key="{}" data-can-write="{can_write_attr}" data-user-id="{}" data-user-role="{}"{kind_attr}>
  <a class="skip-link" href="#main-content">본문으로 건너뛰기</a>
  <div class="shell">
    <nav class="app-rail" aria-label="모아 앱">{rail_links}</nav>
    <header class="topbar">
      <div class="topbar__left">
        <button id="sidebar-toggle" class="btn btn--icon btn--quiet" type="button" aria-label="사이드바 접기/펼치기" aria-expanded="true"><span class="icon" data-icon="menu"></span></button>
        <a class="brand" href="/community/" aria-label="모아 업무 홈">{}</a>
        <div class="mobile-app-switcher">
          <button id="mobile-app-menu-btn" class="btn btn--quiet btn--small" type="button" aria-haspopup="menu" aria-expanded="false">모아 업무 ▾</button>
          <div id="mobile-app-menu" class="mobile-app-menu" role="menu" hidden>{mobile_links}</div>
        </div>
      </div>
      <div class="topbar__right">
        <button id="comm-search-btn" class="btn btn--quiet btn--small" type="button" aria-keyshortcuts="Control+k Meta+k"><span class="icon" data-icon="search"></span><span>검색</span></button>
        <button id="comm-notify-btn" class="btn btn--icon btn--quiet" type="button" aria-label="받은 알림" aria-haspopup="dialog" aria-controls="notify-dialog"><span class="icon" data-icon="bell"></span><span id="comm-notify-badge" class="badge badge--internal" hidden></span></button>
        {shell_tools}
      </div>
    </header>
    <aside id="comm-sidebar" class="sidebar" aria-label="업무 탐색">
      <div class="sidebar__section">
        <button id="comm-new-btn" class="btn btn--small sidebar__new" type="button" hidden>＋ 새로 만들기</button>
        <nav class="nav" aria-label="주요 메뉴">
          <a class="nav__item" href="/community/"{act_home}><span>업무 홈</span></a>
          <a class="nav__item" href="/community/my-tasks"{act_tasks}><span>내 작업</span></a>
          <a class="nav__item" href="/community/workspace"{act_ws}><span>문서 · 공간</span></a>
          <a class="nav__item" href="/community/suggestions"{act_sug}><span>내 제안</span></a>
          <a class="nav__item" href="/community/cafe"><span>우리 공간 · 카페</span></a>
        </nav>
      </div>
      <div id="comm-tree-favorites" class="sidebar__section" hidden></div>
      <div id="comm-tree-recent" class="sidebar__section" hidden></div>
      <div id="comm-tree-spaces" class="sidebar__section"></div>
      <div class="sidebar__footer">
        <button id="comm-recent-open" class="btn btn--quiet btn--small" type="button">최근 본 문서</button>
        <button id="comm-trash-open" class="btn btn--quiet btn--small" type="button">내 휴지통</button>
      </div>
    </aside>
    <main id="main-content" class="main" tabindex="-1">
      {}
    </main>
  </div>
  <dialog id="notify-dialog" class="modal modal--form" aria-labelledby="notify-dialog-title">
    <div class="modal__head">
      <h2 id="notify-dialog-title" class="modal__title">받은 알림</h2>
      <button type="button" class="btn btn--quiet btn--small" id="notify-read-all">모두 읽음</button>
      <button type="button" class="btn btn--icon btn--plain" data-dialog-close aria-label="닫기"><span class="icon" data-icon="x"></span></button>
    </div>
    <div id="notify-list" class="modal__body"></div>
  </dialog>
  <dialog id="recent-dialog" class="modal modal--form" aria-labelledby="recent-dialog-title">
    <div class="modal__head">
      <h2 id="recent-dialog-title" class="modal__title">최근 본 페이지</h2>
      <button type="button" class="btn btn--quiet btn--small" id="recent-clear-btn">최근 기록 지우기</button>
      <button type="button" class="btn btn--icon btn--plain" data-dialog-close aria-label="닫기"><span class="icon" data-icon="x"></span></button>
    </div>
    <div id="recent-list" class="modal__body"></div>
  </dialog>
  {trash_dialogs}
  {usage_guide}
  {design_dialog}
  {help_dialog}
  {changelog_dialog}
  {messenger}
  {icon_templates}
</body>
</html>"##,
        escape_html(prefs.theme.as_deref().unwrap_or("")),
        if prefs.theme.is_some() { "1" } else { "0" },
        if prefs.high_contrast { "high" } else { "normal" },
        escape_html(&prefs.wordmark),
        escape_html(&prefs.motion),
        escape_html(params.title),
        escape_html(&csrf),
        escape_html(params.area),
        escape_html(params.help_key),
        session.user.id,
        escape_html(&session.user.role),
        render_moa_wordmark(),
        params.body_html,
    )
}

/// Renders Community Work Home (`GET /community/`).
pub async fn work_home_page(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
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

    let body = r##"<section id="work-home" class="work-home" data-work-home="1">
  <header class="work-home__head">
    <div>
      <h1>업무 홈</h1>
      <p class="muted">내 작업, 프로젝트 진행률, 읽지 않은 공지를 한눈에 봅니다.</p>
    </div>
    <div class="work-home__actions">
      <a class="btn btn--quiet" href="/community/my-tasks">내 작업 보기</a>
      <a class="btn btn--quiet" href="/community/workspace">문서 · 공간</a>
    </div>
  </header>
  <div id="work-home-notices" class="work-home__notices" hidden></div>
  <div class="work-home__grid">
    <section id="work-home-tasks" class="work-card" aria-labelledby="work-home-tasks-title">
      <h2 id="work-home-tasks-title">내 작업 요약</h2>
      <div id="work-home-tasks-body" class="muted">불러오는 중…</div>
    </section>
    <section id="work-home-projects" class="work-card" aria-labelledby="work-home-projects-title">
      <h2 id="work-home-projects-title">내 프로젝트</h2>
      <div id="work-home-projects-body" class="muted">불러오는 중…</div>
    </section>
    <section id="work-home-recent" class="work-card" aria-labelledby="work-home-recent-title">
      <h2 id="work-home-recent-title">최근 본 문서</h2>
      <div id="work-home-recent-body" class="muted">불러오는 중…</div>
    </section>
  </div>
</section>"##;

    let html = render_community_shell(
        &state,
        &headers,
        &session,
        CommunityShellParams {
            title: "업무 홈",
            active_nav: "work-home",
            help_key: "community-today",
            area: "work",
            page_kind: None,
            body_html: body,
            extra_scripts: &["community/work.js", "community/briefing.js"],
            extra_css: &[],
        },
    )
    .await;
    no_store_html(StatusCode::OK, html)
}

/// Renders Community Workspace or Suggestions page (`GET /community/workspace`, `GET /community/suggestions`).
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

    let (title, active_nav, body, scripts): (&str, &str, &str, &[&str]) = if is_suggestions {
        (
            "내 제안",
            "suggestions",
            r##"<section id="suggestions-page" class="comm-workspace" data-view="suggestions">
  <header class="comm-workspace__head">
    <h1>내 수정 제안</h1>
    <p class="muted">다른 사람의 문서에 보낸 수정 제안과 처리 결과를 확인합니다.</p>
  </header>
  <div id="suggestions-root" class="muted">불러오는 중…</div>
</section>"##,
            &["community/suggestions.js"],
        )
    } else {
        (
            "문서 · 공간",
            "workspace",
            r##"<section id="workspace" class="comm-workspace" data-view="workspace">
  <header class="comm-workspace__head">
    <div id="ws-space-tabs" class="space-tabs" role="tablist" aria-label="공간 선택"></div>
    <div class="ws-controls">
      <label class="field"><span class="sr-only">문서 검색</span><input id="ws-search" type="search" placeholder="제목 · 내용 검색" maxlength="100"></label>
      <label class="field"><span class="sr-only">상태 거르기</span><select id="ws-status"><option value="">모든 상태</option><option value="todo">할 일</option><option value="doing">진행</option><option value="review">검토</option><option value="done">완료</option><option value="hold">보류</option><option value="none">없음</option></select></label>
      <button id="ws-select-toggle" class="btn btn--quiet btn--small" type="button">선택하기</button>
      <button id="ws-new-page" class="btn btn--small" type="button" hidden>새 페이지</button>
    </div>
  </header>
  <div id="ws-shared-strip" class="ws-shared" hidden></div>
  <div id="ws-recent-strip" class="ws-recent" hidden></div>
  <div id="ws-pages-list" class="ws-pages">불러오는 중…</div>
</section>"##,
            &["community/work.js", "community/templates.js", "community/palettes.js"],
        )
    };

    let html = render_community_shell(
        &state,
        &headers,
        &session,
        CommunityShellParams {
            title,
            active_nav,
            help_key: "community-home",
            area: "work",
            page_kind: None,
            body_html: body,
            extra_scripts: scripts,
            extra_css: &[],
        },
    )
    .await;
    no_store_html(StatusCode::OK, html)
}

/// Redirects legacy `/community/today` permanently (`308`) to `/community/my-tasks`.
pub async fn today_page() -> Response {
    redirect_permanent("/community/my-tasks")
}

/// Renders Community My Tasks page (`GET /community/my-tasks`).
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

    let body = r##"<section id="my-tasks" class="my-tasks" data-my-tasks="1">
  <header class="my-tasks__head">
    <div>
      <h1>내 작업</h1>
      <p class="muted">기한별로 묶어 보고 빠르게 완료하거나 새 할 일을 추가하세요.</p>
    </div>
    <div class="my-tasks__actions">
      <label class="toggle"><input type="checkbox" id="my-tasks-show-done"> <span>끝난 작업 보기</span></label>
    </div>
  </header>
  <div class="my-tasks__split">
    <div id="my-tasks-buckets" class="my-tasks__list">불러오는 중…</div>
    <aside id="task-detail-pane" class="task-detail" aria-label="작업 상세" hidden></aside>
  </div>
</section>"##;

    let html = render_community_shell(
        &state,
        &headers,
        &session,
        CommunityShellParams {
            title: "내 작업",
            active_nav: "my-tasks",
            help_key: "community-today",
            area: "work",
            page_kind: None,
            body_html: body,
            extra_scripts: &["community/work.js"],
            extra_css: &[],
        },
    )
    .await;
    no_store_html(StatusCode::OK, html)
}

/// Renders a community page / project / task / database shell (`GET /community/p/:id`).
/// Applies dynamic `frame-src` CSP when `COMMUNITY_EMBED_FRAMES=1` and records admin-all views.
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
        return render_not_found_shell(&state, &headers, &session).await;
    };

    let row = match community_page_row_nodoc(state.db.pool(), public_id, &session.user).await {
        Ok(Some(r)) => r,
        Ok(None) => return render_not_found_shell(&state, &headers, &session).await,
        Err(_) => return no_store_html(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류".to_string()),
    };

    let (ok, reason) = community_authz::decide_page_read(&session.user, &row);
    if !ok {
        audit_community(
            &state,
            &ctx,
            Some(&session.user),
            "page.view",
            Some("page"),
            Some(row.id),
            Some(&row.title),
            "deny",
            Some(reason),
            Some(&json!({ "public_id": public_id.to_string() })),
            "페이지 열기 거부",
        )
        .await;
        return render_not_found_shell(&state, &headers, &session).await;
    }

    if reason == "admin_all" || reason == "board_moderator" {
        audit_community(
            &state,
            &ctx,
            Some(&session.user),
            "page.view",
            Some("page"),
            Some(row.id),
            Some(&row.title),
            "allow",
            None,
            Some(&json!({ "public_id": public_id.to_string(), "granted_by": reason })),
            "관리 권한으로 페이지 열기",
        )
        .await;
    }

    let page_kind = if row.db_self_purpose.as_deref() == Some("project") {
        "project"
    } else if matches!(
        row.db_row_purpose.as_deref(),
        Some("project") | Some("my_tasks")
    ) {
        "task"
    } else if row.db_self_id.is_some() {
        "db"
    } else {
        "doc"
    };

    let area = if row.space_area == "cafe" || row.pub_area.as_deref() == Some("cafe") {
        "cafe"
    } else {
        "work"
    };

    let pid_esc = escape_html(&public_id.to_string());
    let body = match page_kind {
        "task" => format!(
            r##"<section id="task-full" class="task-full" data-page-id="{pid_esc}" data-page-kind="task">
  <div id="task-full-body" class="muted">작업을 불러오는 중…</div>
</section>"##
        ),
        "project" | "db" => format!(
            r##"<section id="page-root" class="page-root" data-page-id="{pid_esc}" data-page-kind="{page_kind}">
  <div id="page-header"></div>
  <div id="db-wrap" class="db-wrap"><div class="muted">데이터베이스를 불러오는 중…</div></div>
  <div id="page-doc-wrap"></div>
</section>"##
        ),
        _ => format!(
            r##"<section id="page-root" class="page-root" data-page-id="{pid_esc}" data-page-kind="doc">
  <div id="page-header"></div>
  <div id="page-doc-wrap"><div class="muted">문서를 불러오는 중…</div></div>
  <div id="page-children-wrap"></div>
  <div id="page-backlinks-wrap"></div>
  <div id="page-comments-wrap"></div>
</section>"##
        ),
    };

    let html = render_community_shell(
        &state,
        &headers,
        &session,
        CommunityShellParams {
            title: &row.title,
            active_nav: if page_kind == "task" {
                "my-tasks"
            } else {
                "workspace"
            },
            help_key: "community-page",
            area,
            page_kind: Some(page_kind),
            body_html: &body,
            extra_scripts: &[
                "community/doc-render.js",
                "community/page.js",
                "community/editor-loader.js",
                "community/database.js",
                "community/embeds.js",
                "community/export.js",
                "community/work.js",
            ],
            extra_css: &[],
        },
    )
    .await;

    let mut resp = no_store_html(StatusCode::OK, html);
    let embed_frames = std::env::var("COMMUNITY_EMBED_FRAMES").ok().as_deref() == Some("1");
    if let Ok(Some(csp)) = community_embed_csp_header(state.db.pool(), embed_frames).await {
        if let Ok(hv) = HeaderValue::from_str(&csp) {
            resp.headers_mut().insert(CONTENT_SECURITY_POLICY, hv);
        }
    }
    resp
}

async fn render_not_found_shell(
    state: &CommunityState,
    headers: &HeaderMap,
    session: &SessionUser,
) -> Response {
    let html = render_community_shell(
        state,
        headers,
        session,
        CommunityShellParams {
            title: "페이지를 찾을 수 없습니다",
            active_nav: "workspace",
            help_key: "community-home",
            area: "work",
            page_kind: None,
            body_html: r##"<section class="empty-state"><h1>페이지를 찾을 수 없습니다</h1><p class="muted">삭제되었거나 볼 수 있는 권한이 없습니다.</p><a class="btn" href="/community/">업무 홈으로</a></section>"##,
            extra_scripts: &[],
            extra_css: &[],
        },
    )
    .await;
    no_store_html(StatusCode::NOT_FOUND, html)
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

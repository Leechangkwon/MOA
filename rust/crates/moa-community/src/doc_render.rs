use std::collections::{HashMap, HashSet};
use std::net::IpAddr;

use moa_web::html::escape_html;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use crate::doc::{
    color_values, embed_host, is_embed_host, is_external, is_uuid_lower, mention_shape_ok,
    palette_name, plain_segments, scheme_ok,
};
use crate::doc_markdown::safe_href;

pub const COMMUNITY_EMBED_SANDBOX: &str =
    "allow-scripts allow-same-origin allow-presentation allow-popups";

pub const MARK_ORDER: [&str; 8] = [
    "code",
    "color",
    "strike",
    "underline",
    "italic",
    "bold",
    "link",
    "mention",
];

pub const CHILD_PAGE_UNREADABLE: &str = "볼 수 없는 페이지";
pub const FILE_UNREADABLE: &str = "볼 수 없는 파일";
pub const EMBED_WAITING: &str = "허용 대기 · 새 탭에서 열기";
pub const EMBED_BLOCKED: &str = "허용 목록 밖의 임베드";
pub const MENTION_UNREADABLE: &str = "볼 수 없음";

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PageTitleEntry {
    pub title: String,
    #[serde(default)]
    pub icon: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileTitleEntry {
    pub name: String,
    #[serde(default)]
    pub size: i64,
    #[serde(default)]
    pub image: bool,
    #[serde(default)]
    pub scan_status: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmbedContext {
    #[serde(default)]
    pub hosts: Vec<String>,
    #[serde(default)]
    pub frames: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublicLinkEntry {
    pub title: String,
    pub url: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncedEntry {
    #[serde(default)]
    pub blocks: Option<Vec<Value>>,
    #[serde(default)]
    pub message: String,
    #[serde(default)]
    pub page_id: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DbViewEntry {
    pub title: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RenderContext {
    pub base: String,
    pub tbox_base: String,
    pub print: bool,
    pub export: bool,
    pub public: bool,
    pub attachment_page: Option<String>,
    pub child_titles: HashMap<String, PageTitleEntry>,
    pub link_titles: HashMap<String, PageTitleEntry>,
    pub page_href: HashMap<String, String>,
    pub file_titles: HashMap<String, FileTitleEntry>,
    pub file_href: HashMap<String, String>,
    pub attachment_titles: HashMap<String, FileTitleEntry>,
    pub attachment_href: HashMap<String, String>,
    /// Keyed by `"user:<id>"` or `"page:<uuid>"`.
    pub mention_labels: HashMap<String, String>,
    pub embeds: EmbedContext,
    pub embed_domains: Vec<String>,
    pub public_links: HashMap<String, PublicLinkEntry>,
    pub synced: HashMap<String, SyncedEntry>,
    pub db_views: HashMap<String, DbViewEntry>,
    /// Keyed by `automation_id` -> `can_press`.
    pub buttons: HashMap<String, bool>,
}

impl Default for RenderContext {
    fn default() -> Self {
        Self {
            base: "/community".to_string(),
            tbox_base: "/tbox".to_string(),
            print: false,
            export: false,
            public: false,
            attachment_page: None,
            child_titles: HashMap::new(),
            link_titles: HashMap::new(),
            page_href: HashMap::new(),
            file_titles: HashMap::new(),
            file_href: HashMap::new(),
            attachment_titles: HashMap::new(),
            attachment_href: HashMap::new(),
            mention_labels: HashMap::new(),
            embeds: EmbedContext::default(),
            embed_domains: Vec::new(),
            public_links: HashMap::new(),
            synced: HashMap::new(),
            db_views: HashMap::new(),
            buttons: HashMap::new(),
        }
    }
}

fn community_url(ctx: &RenderContext, path: &str) -> String {
    let base = if ctx.base.is_empty() {
        "/community"
    } else {
        ctx.base.trim_end_matches('/')
    };
    format!("{base}{path}")
}

fn tbox_url(ctx: &RenderContext, path: &str) -> String {
    let base = if ctx.tbox_base.is_empty() {
        "/tbox"
    } else {
        ctx.tbox_base.trim_end_matches('/')
    };
    format!("{base}{path}")
}

/// Renders a block document into read-only SSR HTML (`DocRender::html()`).
/// Produces zero `<script>` tags or inline `style=` attributes.
pub fn render_doc_html(doc: &Value, ctx: &RenderContext) -> String {
    let owned_doc;
    let effective = if ctx.public {
        owned_doc = public_document(doc, ctx);
        &owned_doc
    } else {
        doc
    };
    let blocks = effective
        .get("blocks")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    format!("<div class=\"doc\">{}</div>", render_blocks(blocks, blocks, ctx))
}

fn render_blocks(list: &[Value], root_blocks: &[Value], ctx: &RenderContext) -> String {
    let mut out = String::new();
    let mut open_tag = "";

    for block_val in list {
        let Some(block) = block_val.as_object() else {
            out.push_str(close_list(open_tag));
            open_tag = "";
            out.push_str("<div class=\"block-unsupported\">지원하지 않는 블록</div>");
            continue;
        };
        let Some(btype) = block.get("type").and_then(Value::as_str) else {
            out.push_str(close_list(open_tag));
            open_tag = "";
            out.push_str("<div class=\"block-unsupported\">지원하지 않는 블록</div>");
            continue;
        };
        let want = match btype {
            "bulleted" => "ul",
            "numbered" => "ol",
            _ => "",
        };
        if want != open_tag {
            out.push_str(close_list(open_tag));
            open_tag = want;
            if want == "ul" {
                out.push_str("<ul class=\"doc-ul\">");
            } else if want == "ol" {
                out.push_str("<ol class=\"doc-ol\">");
            }
        }
        out.push_str(&render_block(block, root_blocks, ctx));
    }

    out.push_str(close_list(open_tag));
    out
}

fn close_list(open_tag: &str) -> &'static str {
    match open_tag {
        "ul" => "</ul>",
        "ol" => "</ol>",
        _ => "",
    }
}

fn render_block(block: &Map<String, Value>, root_blocks: &[Value], ctx: &RenderContext) -> String {
    if ctx.export || ctx.print {
        if let Some(res) = export_resource(block, root_blocks, ctx) {
            return res;
        }
    }

    let btype = block.get("type").and_then(Value::as_str).unwrap_or("");
    if btype == "synced_source" {
        let children = block
            .get("children")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        return format!(
            "<div class=\"doc-synced\">{}</div>",
            render_blocks(children, root_blocks, ctx)
        );
    }
    if btype == "synced_ref" {
        let sid = block.get("source_id").and_then(Value::as_str).unwrap_or("");
        let fallback_msg = "볼 수 없는 원본";
        return match ctx.synced.get(sid) {
            None => format!("<div class=\"doc-synced\"><p>{fallback_msg}</p></div>"),
            Some(s) => {
                let inner = match &s.blocks {
                    Some(b) => render_blocks(b, b, ctx),
                    None => {
                        let msg = if s.message.is_empty() {
                            fallback_msg
                        } else {
                            &s.message
                        };
                        format!("<p>{}</p>", escape_html(msg))
                    }
                };
                let link = match &s.page_id {
                    Some(pid) if !pid.is_empty() => format!(
                        "<a href=\"{}\">원본에서 고치기</a>",
                        escape_html(&community_url(ctx, &format!("/p/{pid}")))
                    ),
                    _ => String::new(),
                };
                format!("<div class=\"doc-synced\">{inner}{link}</div>")
            }
        };
    }

    let id = block.get("id").and_then(Value::as_str).unwrap_or("");
    let id_attr = if id.is_empty() {
        String::new()
    } else {
        format!(" id=\"block-{}\"", escape_html(id))
    };
    let text = block
        .get("text")
        .and_then(Value::as_array)
        .map(|a| render_rich(a, ctx))
        .unwrap_or_default();
    let kids = block
        .get("children")
        .and_then(Value::as_array)
        .map(|a| render_blocks(a, root_blocks, ctx))
        .unwrap_or_default();

    match btype {
        "db_view" => {
            let label = match ctx.db_views.get(id) {
                Some(w) => format!("{} · {}", w.title, w.name),
                None => "볼 수 없는 데이터베이스".to_string(),
            };
            format!(
                "<section class=\"panel db-widget\"{id_attr}><h3 class=\"panel__title\">{}</h3></section>",
                escape_html(&label)
            )
        }
        "button" => {
            let aid = block
                .get("automation_id")
                .and_then(Value::as_str)
                .unwrap_or("");
            let can = ctx.buttons.get(aid).copied() == Some(true);
            let label = block.get("label").and_then(Value::as_str).unwrap_or("");
            format!(
                "<button type=\"button\" class=\"btn\"{id_attr} data-automation-id=\"{}\"{}>{}</button>",
                escape_html(aid),
                if can { "" } else { " disabled" },
                escape_html(label)
            )
        }
        "paragraph" => format!("<p class=\"{}\"{id_attr}>{text}</p>{kids}", cls("doc-p", block)),
        "heading" => {
            let level = block
                .get("level")
                .and_then(Value::as_i64)
                .map(|l| l.clamp(1, 3))
                .unwrap_or(1);
            let tag = format!("h{level}");
            let c = cls(&format!("doc-h{level}"), block);
            format!("<{tag} class=\"{c}\"{id_attr}>{text}</{tag}>{kids}")
        }
        "bulleted" | "numbered" => {
            format!("<li class=\"{}\"{id_attr}>{text}{kids}</li>", cls("doc-li", block))
        }
        "to_do" => {
            let done = block.get("checked").and_then(Value::as_bool) == Some(true);
            let base = if done { "doc-todo is-done" } else { "doc-todo" };
            format!(
                "<div class=\"{}\"{id_attr}><span class=\"doc-todo__box\" aria-hidden=\"true\">{}</span><span class=\"doc-todo__text\">{text}</span></div>{kids}",
                cls(base, block),
                if done { "✔" } else { "" }
            )
        }
        "quote" => format!(
            "<blockquote class=\"{}\"{id_attr}>{text}</blockquote>{kids}",
            cls("doc-quote", block)
        ),
        "callout" => {
            let icon = block.get("icon").and_then(Value::as_str).unwrap_or("");
            format!(
                "<div class=\"{}\"{id_attr}><span class=\"doc-callout__icon\" aria-hidden=\"true\">{}</span><span class=\"doc-callout__text\">{text}</span></div>{kids}",
                cls("doc-callout", block),
                escape_html(icon)
            )
        }
        "divider" => format!("<hr class=\"doc-divider\"{id_attr}>"),
        "code" => {
            let code = block.get("code").and_then(Value::as_str).unwrap_or("");
            let lang = block
                .get("language")
                .and_then(Value::as_str)
                .unwrap_or("plain");
            let cap = block
                .get("caption")
                .and_then(Value::as_array)
                .map(|a| render_rich(a, ctx))
                .unwrap_or_default();
            let cap_html = if cap.is_empty() {
                String::new()
            } else {
                format!("<p class=\"doc-code__caption\">{cap}</p>")
            };
            format!(
                "<div class=\"doc-code\"{id_attr}><span class=\"doc-code__lang\">{}</span><pre><code>{}</code></pre>{cap_html}</div>",
                escape_html(lang),
                escape_html(code)
            )
        }
        "toc" => render_toc(root_blocks, &id_attr),
        "child_page" => {
            let child_id = block.get("page_id").and_then(Value::as_str).unwrap_or("");
            match ctx.child_titles.get(child_id) {
                None => format!(
                    "<div class=\"card card--soon doc-child-page\"{id_attr}><span class=\"card__title\">{CHILD_PAGE_UNREADABLE}</span></div>"
                ),
                Some(entry) => {
                    let icon_prefix = match entry.icon.as_deref() {
                        Some(ic) if !ic.is_empty() => format!("{ic} "),
                        _ => String::new(),
                    };
                    let label = format!("{icon_prefix}{}", entry.title);
                    let href = community_url(ctx, &format!("/p/{child_id}"));
                    format!(
                        "<a class=\"card card--link doc-child-page\" href=\"{}\"{id_attr}><span class=\"card__title\">{}</span></a>",
                        escape_html(&href),
                        escape_html(&label)
                    )
                }
            }
        }
        "toggle" => {
            let open_attr = if ctx.print || ctx.export { " open" } else { "" };
            format!(
                "<details class=\"{}\"{id_attr}{open_attr}><summary class=\"doc-toggle__summary\">{text}</summary><div class=\"doc-toggle__body\">{kids}</div></details>",
                cls("doc-toggle", block)
            )
        }
        "column_list" => {
            let n = block
                .get("children")
                .and_then(Value::as_array)
                .map(Vec::len)
                .unwrap_or(0);
            let cols_cls = if n == 3 { "3" } else { "2" };
            format!(
                "<div class=\"doc-columns doc-columns--{cols_cls}\"{id_attr}>{kids}</div>"
            )
        }
        "column" => format!("<div class=\"doc-column\"{id_attr}>{kids}</div>"),
        "table" => {
            let rows = block
                .get("rows")
                .and_then(Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            let head_row = block.get("header_row").and_then(Value::as_bool) == Some(true);
            let head_col = block.get("header_col").and_then(Value::as_bool) == Some(true);
            let covered = covered_cells(rows);
            let mut html = format!(
                "<div class=\"doc-table-wrap\"{id_attr}><table class=\"doc-table\"><tbody>"
            );
            for (ri, row_val) in rows.iter().enumerate() {
                let row_cls = row_val
                    .get("color")
                    .and_then(Value::as_str)
                    .and_then(color_class);
                html.push_str("<tr");
                if let Some(rc) = row_cls {
                    html.push_str(&format!(" class=\"{}\"", escape_html(&rc)));
                }
                html.push('>');
                let cells = row_val
                    .get("cells")
                    .and_then(Value::as_array)
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                for (ci, cell_val) in cells.iter().enumerate() {
                    if covered.contains(&(ri, ci)) {
                        continue;
                    }
                    let tag = if (head_row && ri == 0) || (head_col && ci == 0) {
                        "th"
                    } else {
                        "td"
                    };
                    let cell_cls = cell_val
                        .get("color")
                        .and_then(Value::as_str)
                        .and_then(color_class);
                    let rs = cell_val
                        .get("rowspan")
                        .and_then(Value::as_i64)
                        .filter(|&n| n > 1)
                        .map(|n| format!(" rowspan=\"{n}\""))
                        .unwrap_or_default();
                    let cs = cell_val
                        .get("colspan")
                        .and_then(Value::as_i64)
                        .filter(|&n| n > 1)
                        .map(|n| format!(" colspan=\"{n}\""))
                        .unwrap_or_default();
                    let cell_html = cell_val
                        .get("text")
                        .and_then(Value::as_array)
                        .map(|a| render_rich(a, ctx))
                        .unwrap_or_default();
                    let cls_suffix = match cell_cls {
                        Some(cc) => format!(" {}", escape_html(&cc)),
                        None => String::new(),
                    };
                    html.push_str(&format!(
                        "<{tag}{rs}{cs} class=\"doc-table__cell{cls_suffix}\">{cell_html}</{tag}>"
                    ));
                }
                html.push_str("</tr>");
            }
            html.push_str("</tbody></table></div>");
            html
        }
        "link_to_page" => {
            let link_id = block
                .get("page_id")
                .and_then(Value::as_str)
                .filter(|s| is_uuid_lower(s))
                .unwrap_or("");
            match ctx.link_titles.get(link_id) {
                None => format!(
                    "<div class=\"card card--soon doc-link-page\"{id_attr}><span class=\"card__title\">{CHILD_PAGE_UNREADABLE}</span></div>"
                ),
                Some(entry) => {
                    let icon_prefix = match entry.icon.as_deref() {
                        Some(ic) if !ic.is_empty() => format!("{ic} "),
                        _ => String::new(),
                    };
                    let label = format!("{icon_prefix}{}", entry.title);
                    let href = community_url(ctx, &format!("/p/{link_id}"));
                    format!(
                        "<a class=\"card card--link doc-link-page\" href=\"{}\"{id_attr}><span class=\"card__title\">{}</span></a>",
                        escape_html(&href),
                        escape_html(&label)
                    )
                }
            }
        }
        "image" | "file" => render_media_block(btype, block, &id_attr, ctx),
        "embed" => {
            let eurl = block.get("url").and_then(Value::as_str).unwrap_or("");
            let ehost = embed_host(eurl);
            let listed = ehost
                .as_ref()
                .is_some_and(|h| ctx.embeds.hosts.iter().any(|x| x == h));
            let ecap = block
                .get("caption")
                .and_then(Value::as_array)
                .map(|a| render_rich(a, ctx))
                .unwrap_or_default();
            if listed && ctx.embeds.frames {
                let host = ehost.as_deref().unwrap_or("");
                let cap_html = if ecap.is_empty() {
                    String::new()
                } else {
                    format!("<figcaption class=\"doc-embed__caption\">{ecap}</figcaption>")
                };
                format!(
                    "<figure class=\"doc-embed\"{id_attr}><iframe class=\"doc-embed__frame\" src=\"{}\" sandbox=\"{}\" allow=\"fullscreen; picture-in-picture; encrypted-media\" referrerpolicy=\"strict-origin\" loading=\"lazy\" title=\"{}\"></iframe>{cap_html}</figure>",
                    escape_html(eurl),
                    escape_html(COMMUNITY_EMBED_SANDBOX),
                    escape_html(&format!("임베드 — {host}"))
                )
            } else if listed {
                let host = ehost.as_deref().unwrap_or("");
                let cap_html = if ecap.is_empty() {
                    String::new()
                } else {
                    format!("<p class=\"doc-embed__caption\">{ecap}</p>")
                };
                format!(
                    "<div class=\"doc-embed\"{id_attr}><a class=\"card card--link\" href=\"{}\" target=\"_blank\" rel=\"noopener noreferrer\"><span class=\"card__title\">{}</span><span class=\"card__meta\">{EMBED_WAITING}</span></a>{cap_html}</div>",
                    escape_html(eurl),
                    escape_html(&format!("임베드 — {host}"))
                )
            } else {
                let meta_html = match ehost {
                    Some(h) => format!("<span class=\"card__meta\">{}</span>", escape_html(&h)),
                    None => String::new(),
                };
                format!(
                    "<div class=\"doc-embed\"{id_attr}><div class=\"card card--soon\"><span class=\"card__title\">{EMBED_BLOCKED}</span>{meta_html}</div></div>"
                )
            }
        }
        _ => "<div class=\"block-unsupported\">지원하지 않는 블록</div>".to_string(),
    }
}

fn render_media_block(
    btype: &str,
    block: &Map<String, Value>,
    id_attr: &str,
    ctx: &RenderContext,
) -> String {
    let fref = block.get("file_ref").and_then(Value::as_str).unwrap_or("");
    let cap = block
        .get("caption")
        .and_then(Value::as_array)
        .map(|a| render_rich(a, ctx))
        .unwrap_or_default();

    if let Some(aref) = fref.strip_prefix("att:").filter(|s| is_uuid_lower(s)) {
        let apage = ctx
            .attachment_page
            .as_deref()
            .filter(|s| is_uuid_lower(s))
            .unwrap_or("");
        let aent = if apage.is_empty() {
            None
        } else {
            ctx.attachment_titles.get(aref)
        };
        let Some(entry) = aent else {
            return format!(
                "<div class=\"doc-file\"{id_attr}><div class=\"card card--soon\"><span class=\"card__title\">{FILE_UNREADABLE}</span></div></div>"
            );
        };
        let abase = format!("/api/pages/{apage}/attachments/{aref}");
        if btype == "image" && entry.image && entry.scan_status == "clean" {
            let cap_html = if cap.is_empty() {
                String::new()
            } else {
                format!("<figcaption class=\"doc-image__caption\">{cap}</figcaption>")
            };
            return format!(
                "<figure class=\"doc-image {}\"{id_attr}><img class=\"doc-image__img\" src=\"{}\" alt=\"{}\" loading=\"lazy\">{cap_html}</figure>",
                image_width_class(block),
                escape_html(&community_url(ctx, &format!("{abase}/raw"))),
                escape_html(&entry.name)
            );
        }
        let cap_html = if cap.is_empty() {
            String::new()
        } else {
            format!("<p class=\"doc-file__caption\">{cap}</p>")
        };
        return format!(
            "<div class=\"doc-file\"{id_attr}><a class=\"card card--link\" href=\"{}\"><span class=\"card__title\">{}</span><span class=\"card__meta\">{}</span></a>{cap_html}</div>",
            escape_html(&community_url(ctx, &format!("{abase}/download"))),
            escape_html(&entry.name),
            escape_html(&size_text(entry.size))
        );
    }

    let tref = fref
        .strip_prefix("tbox:")
        .filter(|s| is_uuid_lower(s))
        .unwrap_or("");
    let Some(entry) = ctx.file_titles.get(tref) else {
        return format!(
            "<div class=\"doc-file\"{id_attr}><div class=\"card card--soon\"><span class=\"card__title\">{FILE_UNREADABLE}</span></div></div>"
        );
    };
    if btype == "image" && entry.image {
        let cap_html = if cap.is_empty() {
            String::new()
        } else {
            format!("<figcaption class=\"doc-image__caption\">{cap}</figcaption>")
        };
        return format!(
            "<figure class=\"doc-image {}\"{id_attr}><img class=\"doc-image__img\" src=\"{}\" alt=\"{}\" loading=\"lazy\">{cap_html}</figure>",
            image_width_class(block),
            escape_html(&tbox_url(ctx, &format!("/api/files/{tref}/preview/raw"))),
            escape_html(&entry.name)
        );
    }
    let cap_html = if cap.is_empty() {
        String::new()
    } else {
        format!("<p class=\"doc-file__caption\">{cap}</p>")
    };
    format!(
        "<div class=\"doc-file\"{id_attr}><a class=\"card card--link\" href=\"{}\"><span class=\"card__title\">{}</span><span class=\"card__meta\">{}</span></a>{cap_html}</div>",
        escape_html(&tbox_url(ctx, &format!("/api/files/{tref}/download"))),
        escape_html(&entry.name),
        escape_html(&size_text(entry.size))
    )
}

fn covered_cells(rows: &[Value]) -> HashSet<(usize, usize)> {
    let mut covered = HashSet::new();
    for (ri, row) in rows.iter().enumerate() {
        let Some(cells) = row.get("cells").and_then(Value::as_array) else {
            continue;
        };
        for (ci, cell) in cells.iter().enumerate() {
            if covered.contains(&(ri, ci)) || !cell.is_object() {
                continue;
            }
            let rs = cell
                .get("rowspan")
                .and_then(Value::as_i64)
                .map(|n| n.clamp(1, 20) as usize)
                .unwrap_or(1);
            let cs = cell
                .get("colspan")
                .and_then(Value::as_i64)
                .map(|n| n.clamp(1, 20) as usize)
                .unwrap_or(1);
            for y in ri..(ri + rs) {
                for x in ci..(ci + cs) {
                    if y != ri || x != ci {
                        covered.insert((y, x));
                    }
                }
            }
        }
    }
    covered
}

fn render_toc(root_blocks: &[Value], id_attr: &str) -> String {
    let mut items = String::new();
    for (id, level, text) in collect_headings(root_blocks) {
        items.push_str(&format!(
            "<li class=\"doc-toc__item doc-toc__item--{level}\"><a href=\"#block-{}\">{}</a></li>",
            escape_html(&id),
            escape_html(&text)
        ));
    }
    if items.is_empty() {
        format!("<nav class=\"doc-toc\"{id_attr}><p class=\"muted\">제목이 아직 없습니다</p></nav>")
    } else {
        format!("<nav class=\"doc-toc\"{id_attr}><ul>{items}</ul></nav>")
    }
}

fn collect_headings(list: &[Value]) -> Vec<(String, i64, String)> {
    let mut out = Vec::new();
    for block in list {
        if block.get("type").and_then(Value::as_str) == Some("heading") {
            if let Some(id) = block.get("id").and_then(Value::as_str) {
                let level = block.get("level").and_then(Value::as_i64).unwrap_or(1);
                let text = block
                    .get("text")
                    .and_then(Value::as_array)
                    .map(|a| plain_segments(a))
                    .unwrap_or_default();
                out.push((id.to_string(), level, text));
            }
        }
        if let Some(ch) = block.get("children").and_then(Value::as_array) {
            out.extend(collect_headings(ch));
        }
    }
    out
}

/// Image width class (`DocRender::imageWidthClass()`).
pub fn image_width_class(block: &Map<String, Value>) -> String {
    if let Some(pct) = block.get("width_pct").and_then(Value::as_i64) {
        if (10..=100).contains(&pct) && pct % 5 == 0 {
            return format!("doc-image--p{pct}");
        }
    }
    let width = match block.get("width").and_then(Value::as_str) {
        Some(w @ ("full" | "wide" | "normal" | "small")) => w,
        _ => "normal",
    };
    format!("doc-image--{width}")
}

/// Integer file size formatting matching `DocRender::sizeText()` and `doc-render.js`.
pub fn size_text(bytes: i64) -> String {
    let b = bytes.max(0);
    if b < 1024 {
        return format!("{b} B");
    }
    if b < 1_048_576 {
        let t = (b * 10 + 512) / 1024;
        return format!("{}.{} KB", t / 10, t % 10);
    }
    let t = (b * 10 + 524_288) / 1_048_576;
    format!("{}.{} MB", t / 10, t % 10)
}

fn cls(base: &str, block: &Map<String, Value>) -> String {
    let mut out = vec![base.to_string()];
    if let Some(col) = block.get("color").and_then(Value::as_str) {
        if let Some(cc) = color_class(col) {
            out.push(cc);
        }
    }
    if let Some(al @ ("center" | "right")) = block.get("align").and_then(Value::as_str) {
        out.push(format!("al-{al}"));
    }
    if let Some(sz @ ("small" | "normal" | "large" | "xlarge")) =
        block.get("size").and_then(Value::as_str)
    {
        out.push(format!("sz-{sz}"));
    }
    out.join(" ")
}

fn color_class(color: &str) -> Option<String> {
    if let Some(pal) = palette_name(color) {
        let suffix = if color.ends_with("_bg") { "-bg" } else { "" };
        return Some(format!("pal-{pal}{suffix}"));
    }
    let allowed = color_values();
    if !allowed.iter().any(|c| c == color) {
        return None;
    }
    if let Some(core) = color.strip_suffix("_bg") {
        Some(format!("nt-{core}-bg"))
    } else {
        Some(format!("nt-{color}"))
    }
}

fn mention_parts(value: &Value, ctx: &RenderContext) -> (String, String, &'static str) {
    let unknown = (
        format!("@{MENTION_UNREADABLE}"),
        "<span class=\"doc-mention doc-mention--unknown\">".to_string(),
        "</span>",
    );
    if !mention_shape_ok(value) {
        return unknown;
    }
    let kind = value.get("kind").and_then(Value::as_str).unwrap_or("");
    if kind == "date" {
        let id = value.get("id").and_then(Value::as_str).unwrap_or("");
        return (
            format!("@{id}"),
            "<span class=\"doc-mention\">".to_string(),
            "</span>",
        );
    }
    let key = if kind == "user" {
        let uid = value.get("id").and_then(Value::as_i64).unwrap_or(0);
        format!("user:{uid}")
    } else {
        let pid = value.get("id").and_then(Value::as_str).unwrap_or("");
        format!("page:{pid}")
    };
    let Some(label) = ctx.mention_labels.get(&key) else {
        return unknown;
    };
    if kind == "page" {
        let pid = value.get("id").and_then(Value::as_str).unwrap_or("");
        if ctx.export || ctx.print {
            let mapped = ctx.page_href.get(pid).and_then(|h| safe_href(Some(h)));
            return match mapped {
                None => unknown,
                Some(href) => (
                    format!("@{label}"),
                    format!("<a class=\"doc-mention\" href=\"{}\">", escape_html(&href)),
                    "</a>",
                ),
            };
        }
        let href = community_url(ctx, &format!("/p/{pid}"));
        return (
            format!("@{label}"),
            format!("<a class=\"doc-mention\" href=\"{}\">", escape_html(&href)),
            "</a>",
        );
    }
    (
        format!("@{label}"),
        "<span class=\"doc-mention\">".to_string(),
        "</span>",
    )
}

fn render_rich(text: &[Value], ctx: &RenderContext) -> String {
    let mut out = String::new();
    for seg in text {
        let Some(seg_obj) = seg.as_object() else {
            continue;
        };
        let Some(t) = seg_obj.get("t").and_then(Value::as_str) else {
            continue;
        };
        let marks = seg_obj.get("m").and_then(Value::as_object);
        let mention = marks
            .and_then(|m| m.get("mention"))
            .map(|mv| mention_parts(mv, ctx));
        let mut inner = match &mention {
            Some((m_text, _, _)) => escape_html(m_text),
            None => escape_html(t),
        };

        if let Some(marks_map) = marks {
            for name in MARK_ORDER {
                let Some(val) = marks_map.get(name) else {
                    continue;
                };
                match name {
                    "mention" => {
                        if let Some((_, open, close)) = &mention {
                            inner = format!("{open}{inner}{close}");
                        }
                    }
                    "color" => {
                        if let Some(cs) = val.as_str() {
                            if let Some(klass) = color_class(cs) {
                                inner = format!("<span class=\"{klass}\">{inner}</span>");
                            }
                        }
                    }
                    "link" => {
                        if mention.is_some() {
                            continue;
                        }
                        let Some(href) = val.get("href").and_then(Value::as_str) else {
                            continue;
                        };
                        if (ctx.export || ctx.print) && href.starts_with("page:") {
                            let mapped = if scheme_ok(href) {
                                ctx.page_href
                                    .get(&href[5..])
                                    .and_then(|h| safe_href(Some(h)))
                            } else {
                                None
                            };
                            inner = match mapped {
                                None => CHILD_PAGE_UNREADABLE.to_string(),
                                Some(m_href) => format!(
                                    "<a class=\"doc-link\" href=\"{}\">{inner}</a>",
                                    escape_html(&m_href)
                                ),
                            };
                            continue;
                        }
                        if !scheme_ok(href) {
                            continue;
                        }
                        let mut attr = format!(" href=\"{}\"", escape_html(href));
                        if is_external(href) {
                            attr.push_str(" target=\"_blank\" rel=\"noopener noreferrer\"");
                        }
                        inner = format!("<a class=\"doc-link\"{attr}>{inner}</a>");
                    }
                    _ => {
                        if val.as_bool() != Some(true) {
                            continue;
                        }
                        let tag = match name {
                            "code" => "code",
                            "strike" => "s",
                            "underline" => "u",
                            "italic" => "em",
                            "bold" => "strong",
                            _ => continue,
                        };
                        let cls_attr = if name == "code" {
                            " class=\"doc-inline-code\""
                        } else {
                            ""
                        };
                        inner = format!("<{tag}{cls_attr}>{inner}</{tag}>");
                    }
                }
            }
        }
        out.push_str(&inner);
    }
    out
}

fn public_document(doc: &Value, ctx: &RenderContext) -> Value {
    let blocks = doc
        .get("blocks")
        .and_then(Value::as_array)
        .map(|arr| public_walk(arr, ctx))
        .unwrap_or_default();
    json!({ "schema": 1, "blocks": blocks })
}

fn public_rich(segments: &[Value], ctx: &RenderContext) -> Vec<Value> {
    segments
        .iter()
        .map(|s| {
            let Some(mut obj) = s.as_object().cloned() else {
                return s.clone();
            };
            let mut m = obj
                .get("m")
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default();
            if m.remove("mention").is_some() {
                obj.insert("t".to_string(), Value::String("@".to_string()));
            }
            if let Some(href) = m
                .get("link")
                .and_then(|l| l.get("href"))
                .and_then(Value::as_str)
                .map(str::to_string)
            {
                if let Some(pid) = href.strip_prefix("page:") {
                    match ctx.public_links.get(pid) {
                        None => {
                            obj.insert("t".to_string(), Value::String("비공개 페이지".to_string()));
                            m.remove("link");
                        }
                        Some(entry) => {
                            obj.insert("t".to_string(), Value::String(entry.title.clone()));
                            m.insert("link".to_string(), json!({ "href": entry.url }));
                        }
                    }
                }
            }
            obj.insert("m".to_string(), Value::Object(m));
            Value::Object(obj)
        })
        .collect()
}

fn public_walk(blocks: &[Value], ctx: &RenderContext) -> Vec<Value> {
    let mut out = Vec::new();
    for b_val in blocks {
        let Some(mut b) = b_val.as_object().cloned() else {
            continue;
        };
        let btype = b.get("type").and_then(Value::as_str).unwrap_or("");
        let mut label: Option<String> = None;
        let mut href: Option<String> = None;

        match btype {
            "file" | "image" => {
                let is_att = b
                    .get("file_ref")
                    .and_then(Value::as_str)
                    .is_some_and(|r| r.starts_with("att:"));
                label = Some(if is_att {
                    FILE_UNREADABLE.to_string()
                } else {
                    "로그인이 필요한 파일".to_string()
                });
            }
            "db_view" => {
                label = Some("로그인 필요".to_string());
            }
            "button" => {
                label = Some(
                    b.get("label")
                        .and_then(Value::as_str)
                        .unwrap_or("버튼")
                        .to_string(),
                );
            }
            "child_page" | "link_to_page" => {
                let pid = b.get("page_id").and_then(Value::as_str).unwrap_or("");
                if let Some(e) = ctx.public_links.get(pid) {
                    label = Some(e.title.clone());
                    href = Some(e.url.clone());
                } else {
                    label = Some("비공개 페이지".to_string());
                }
            }
            "embed" => {
                let url = b.get("url").and_then(Value::as_str).unwrap_or("");
                let host = embed_host(url);
                let allowed = host
                    .as_ref()
                    .is_some_and(|h| ctx.embed_domains.iter().any(|d| d == h));
                if allowed {
                    label = Some(format!("임베드: {}", host.as_deref().unwrap_or("")));
                    href = Some(url.to_string());
                } else {
                    label = Some(EMBED_BLOCKED.to_string());
                }
            }
            "synced_ref" => {
                let sid = b.get("source_id").and_then(Value::as_str).unwrap_or("");
                if let Some(s) = ctx.synced.get(sid) {
                    if let Some(s_blocks) = &s.blocks {
                        out.extend(public_walk(s_blocks, ctx));
                        continue;
                    }
                }
                label = Some("볼 수 없는 원본".to_string());
            }
            "synced_source" => {
                let ch = b
                    .get("children")
                    .and_then(Value::as_array)
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                out.extend(public_walk(ch, ctx));
                continue;
            }
            _ => {}
        }

        if let Some(lbl) = label {
            let m = match href {
                None => json!({}),
                Some(u) => json!({ "link": { "href": u } }),
            };
            b = serde_json::from_value(json!({
                "type": "paragraph",
                "text": [{ "t": lbl, "m": m }]
            }))
            .unwrap_or_default();
        }
        for key in ["text", "caption"] {
            if let Some(arr) = b.get(key).and_then(Value::as_array) {
                b.insert(key.to_string(), Value::Array(public_rich(arr, ctx)));
            }
        }
        if let Some(rows) = b.get_mut("rows").and_then(Value::as_array_mut) {
            for r in rows {
                if let Some(cells) = r.get_mut("cells").and_then(Value::as_array_mut) {
                    for c in cells {
                        if let Some(c_obj) = c.as_object_mut() {
                            let arr = c_obj
                                .get("text")
                                .and_then(Value::as_array)
                                .map(Vec::as_slice)
                                .unwrap_or(&[]);
                            c_obj.insert("text".to_string(), Value::Array(public_rich(arr, ctx)));
                        }
                    }
                }
            }
        }
        if let Some(ch) = b.get("children").and_then(Value::as_array) {
            b.insert("children".to_string(), Value::Array(public_walk(ch, ctx)));
        }
        out.push(Value::Object(b));
    }
    out
}

fn export_resource(
    block: &Map<String, Value>,
    root: &[Value],
    ctx: &RenderContext,
) -> Option<String> {
    let btype = block.get("type").and_then(Value::as_str).unwrap_or("");
    if btype == "child_page" || btype == "link_to_page" {
        let id = block.get("page_id").and_then(Value::as_str).unwrap_or("");
        let map = if btype == "child_page" {
            &ctx.child_titles
        } else {
            &ctx.link_titles
        };
        let entry = map.get(id);
        let href = ctx.page_href.get(id).and_then(|h| safe_href(Some(h)));
        let (Some(ent), Some(h)) = (entry, href) else {
            return Some(format!("<p>{CHILD_PAGE_UNREADABLE}</p>"));
        };
        let label = format!("{} {}", ent.icon.as_deref().unwrap_or(""), ent.title);
        return Some(format!(
            "<p><a href=\"{}\">{}</a></p>",
            escape_html(&h),
            escape_html(label.trim())
        ));
    }
    if btype == "file" || btype == "image" {
        let fref = block.get("file_ref").and_then(Value::as_str).unwrap_or("");
        if let Some(aref) = fref.strip_prefix("att:") {
            let aent = ctx.attachment_titles.get(aref);
            let ahref = ctx
                .attachment_href
                .get(aref)
                .and_then(|h| safe_href(Some(h)));
            let (Some(ent), Some(h)) = (aent, ahref) else {
                return Some(format!("<p>{FILE_UNREADABLE}</p>"));
            };
            let mut label = format!(
                "{}{}",
                if btype == "image" { "그림: " } else { "파일: " },
                ent.name
            );
            if btype == "file" {
                label.push_str(&format!(" ({})", size_text(ent.size)));
            }
            let acaption = block
                .get("caption")
                .and_then(Value::as_array)
                .map(|a| render_rich(a, ctx))
                .unwrap_or_default();
            let cap_html = if acaption.is_empty() {
                String::new()
            } else {
                format!("<p>{acaption}</p>")
            };
            return Some(format!(
                "<p><a href=\"{}\">{}</a></p>{cap_html}",
                escape_html(&h),
                escape_html(&label)
            ));
        }

        let tref = fref.strip_prefix("tbox:").unwrap_or("");
        let entry = ctx.file_titles.get(tref);
        let href = ctx.file_href.get(tref).and_then(|h| safe_href(Some(h)));
        let (Some(ent), Some(h)) = (entry, href) else {
            return Some(format!("<p>{FILE_UNREADABLE}</p>"));
        };
        if btype == "image" && ctx.print && ent.image {
            return None;
        }
        let mut label = format!(
            "{}{}",
            if btype == "image" { "그림: " } else { "파일: " },
            ent.name
        );
        if btype == "file" {
            label.push_str(&format!(" ({})", size_text(ent.size)));
        }
        let caption = block
            .get("caption")
            .and_then(Value::as_array)
            .map(|a| render_rich(a, ctx))
            .unwrap_or_default();
        let cap_html = if caption.is_empty() {
            String::new()
        } else {
            format!("<p>{caption}</p>")
        };
        return Some(format!(
            "<p><a href=\"{}\">{}</a></p>{cap_html}",
            escape_html(&h),
            escape_html(&label)
        ));
    }
    if btype == "embed" {
        let url = block.get("url").and_then(Value::as_str).unwrap_or("");
        let Some(host) = embed_host(url) else {
            return Some(format!("<p>{EMBED_BLOCKED}</p>"));
        };
        if !ctx.embeds.hosts.iter().any(|h| h == &host) {
            return Some(format!("<p>{EMBED_BLOCKED}</p>"));
        }
        let caption = block
            .get("caption")
            .and_then(Value::as_array)
            .map(|a| render_rich(a, ctx))
            .unwrap_or_default();
        let cap_html = if caption.is_empty() {
            String::new()
        } else {
            format!("<p>{caption}</p>")
        };
        return Some(format!(
            "<p><a href=\"{}\" rel=\"noopener noreferrer\">{}</a></p>{cap_html}",
            escape_html(url),
            escape_html(&format!("임베드: {host}"))
        ));
    }
    if btype == "toc" {
        return Some(format!(
            "<nav class=\"doc-toc\"><ul>{}</ul></nav>",
            export_headings(root, ctx)
        ));
    }
    if btype == "db_view" {
        let bid = block.get("id").and_then(Value::as_str).unwrap_or("");
        let text = match ctx.db_views.get(bid) {
            Some(w) => format!("[데이터베이스 보기: {} · {}]", w.title, w.name),
            None => "[볼 수 없는 데이터베이스]".to_string(),
        };
        return Some(format!("<p>{}</p>", escape_html(&text)));
    }
    if btype == "button" {
        let lbl = block.get("label").and_then(Value::as_str).unwrap_or("");
        return Some(format!("<p>{}</p>", escape_html(&format!("[버튼: {lbl}]"))));
    }
    None
}

fn export_headings(blocks: &[Value], ctx: &RenderContext) -> String {
    let mut out = String::new();
    for block in blocks {
        if block.get("type").and_then(Value::as_str) == Some("heading") {
            let id = block.get("id").and_then(Value::as_str).unwrap_or("");
            let rich_html = block
                .get("text")
                .and_then(Value::as_array)
                .map(|a| render_rich(a, ctx))
                .unwrap_or_default();
            let label = strip_html_tags(&rich_html);
            out.push_str(&format!(
                "<li><a href=\"#block-{}\">{label}</a></li>",
                escape_html(id)
            ));
        }
        if let Some(ch) = block.get("children").and_then(Value::as_array) {
            out.push_str(&export_headings(ch, ctx));
        }
    }
    out
}

fn strip_html_tags(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut in_tag = false;
    for ch in input.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out
}

// ─── CSP Frame Sources & Embed Host Filtering (routes.php 7-C) ──────────────

/// Normalizes an embed host (`trim`, lowercase, strip trailing `.`, ASCII-only).
pub fn normalize_embed_host(raw: &str) -> Option<String> {
    let h = raw.trim().to_ascii_lowercase();
    let h = h.trim_end_matches('.');
    if h.is_empty() || h.bytes().any(|b| b <= 0x20 || b >= 0x7f) {
        return None;
    }
    Some(h.to_string())
}

fn extract_url_host(raw_url: &str) -> Option<String> {
    let (_, after_scheme) = raw_url.split_once("://")?;
    let authority = after_scheme.split(['/', '?', '#']).next()?;
    let host_port = authority
        .rsplit_once('@')
        .map(|(_, hp)| hp)
        .unwrap_or(authority);
    if host_port.starts_with('[') {
        let end = host_port.find(']')?;
        return Some(host_port[1..end].to_string());
    }
    let host = host_port
        .split_once(':')
        .map(|(h, _)| h)
        .unwrap_or(host_port);
    if host.is_empty() {
        None
    } else {
        Some(host.to_string())
    }
}

/// Checks whether `host` is the app's own host or a parent/subdomain of it (`community_embed_host_is_self`).
/// Fails closed (returns `true`) if `app_url` or `host` cannot be normalized.
pub fn embed_host_is_self(host: &str, app_url: &str, request_host: Option<&str>) -> bool {
    let Some(self_host) = extract_url_host(app_url).and_then(|h| normalize_embed_host(&h)) else {
        return true;
    };
    let mut names = vec![self_host.clone()];
    if self_host.parse::<IpAddr>().is_ok() {
        if let Some(req) = request_host.filter(|s| !s.is_empty()) {
            let stripped = req
                .rsplit_once(':')
                .filter(|(_, port)| port.bytes().all(|b| b.is_ascii_digit()))
                .map(|(h, _)| h)
                .unwrap_or(req);
            let Some(req_norm) = normalize_embed_host(stripped.trim_matches(['[', ']'])) else {
                return true;
            };
            names.push(req_norm);
        }
    }
    let Some(norm_host) = normalize_embed_host(host) else {
        return true;
    };
    for name in names {
        if norm_host == name
            || norm_host.ends_with(&format!(".{name}"))
            || name.ends_with(&format!(".{norm_host}"))
        {
            return true;
        }
    }
    false
}

/// Filters embed domain allowlist to valid non-self embed hosts.
pub fn filter_embed_hosts(
    hosts: &[String],
    app_url: &str,
    request_host: Option<&str>,
) -> Vec<String> {
    hosts
        .iter()
        .filter(|h| is_embed_host(h) && !embed_host_is_self(h, app_url, request_host))
        .cloned()
        .collect()
}

/// Returns `https://<host>` CSP `frame-src` origins when iframe embedding is enabled.
pub fn extract_csp_frame_sources(
    hosts: &[String],
    app_url: &str,
    request_host: Option<&str>,
    frames_enabled: bool,
) -> Vec<String> {
    if !frames_enabled {
        return Vec::new();
    }
    filter_embed_hosts(hosts, app_url, request_host)
        .into_iter()
        .map(|h| format!("https://{h}"))
        .collect()
}

/// Appends `; frame-src ...` to a base CSP header when allowed and within 3000 bytes (`community_embed_csp`).
pub fn append_csp_frame_src(base_csp: &str, frame_sources: &[String]) -> Option<String> {
    if frame_sources.is_empty() || base_csp.to_ascii_lowercase().contains("frame-src") {
        return None;
    }
    let extended = format!("{base_csp}; frame-src {}", frame_sources.join(" "));
    if extended.len() > 3000 {
        return None;
    }
    Some(extended)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn renders_zero_scripts_or_inline_styles_and_escapes_xss() {
        let doc = json!({
            "schema": 1,
            "blocks": [
                {
                    "id": "00000000-0000-4000-8000-000000000001",
                    "type": "heading",
                    "level": 2,
                    "color": "pal:brand",
                    "align": "center",
                    "text": [
                        { "t": "<script>alert(1)</script>", "m": { "bold": true, "color": "red_bg" } },
                        { "t": "bad", "m": { "link": { "href": "javascript:alert(1)" } } },
                        { "t": "ok", "m": { "link": { "href": "https://example.com" } } }
                    ]
                },
                {
                    "id": "00000000-0000-4000-8000-000000000002",
                    "type": "to_do",
                    "checked": true,
                    "text": [{ "t": "@", "m": { "mention": { "kind": "user", "id": 5 } } }]
                }
            ]
        });

        let mut ctx = RenderContext::default();
        ctx.mention_labels
            .insert("user:5".to_string(), "홍길동".to_string());

        let html = render_doc_html(&doc, &ctx);
        assert!(!html.contains("<script>"));
        assert!(!html.contains("style=\""));
        assert!(!html.contains("javascript:"));
        assert!(html.contains("&lt;script&gt;alert(1)&lt;/script&gt;"));
        assert!(html.contains("class=\"doc-h2 pal-brand al-center\""));
        assert!(html.contains("<strong><span class=\"nt-red-bg\">&lt;script&gt;alert(1)&lt;/script&gt;</span></strong>"));
        assert!(html.contains("target=\"_blank\" rel=\"noopener noreferrer\""));
        assert!(html.contains("<div class=\"doc-todo is-done\""));
        assert!(html.contains("<span class=\"doc-mention\">@홍길동</span>"));
    }

    #[test]
    fn renders_embeds_and_filters_self_hosts_in_csp() {
        let doc = json!({
            "schema": 1,
            "blocks": [{
                "id": "00000000-0000-4000-8000-000000000003",
                "type": "embed",
                "url": "https://www.youtube.com/embed/abc"
            }]
        });

        let mut ctx = RenderContext::default();
        ctx.embeds.hosts = vec!["www.youtube.com".to_string()];
        ctx.embeds.frames = true;
        let iframe_html = render_doc_html(&doc, &ctx);
        assert!(iframe_html.contains("<iframe class=\"doc-embed__frame\""));
        assert!(iframe_html.contains(COMMUNITY_EMBED_SANDBOX));
        assert!(iframe_html.contains("referrerpolicy=\"strict-origin\""));

        ctx.embeds.frames = false;
        let wait_html = render_doc_html(&doc, &ctx);
        assert!(wait_html.contains(EMBED_WAITING));

        ctx.embeds.hosts.clear();
        let blocked_html = render_doc_html(&doc, &ctx);
        assert!(blocked_html.contains(EMBED_BLOCKED));

        let hosts = vec![
            "www.youtube.com".to_string(),
            "moa.qaredi.com".to_string(),
            "sub.moa.qaredi.com".to_string(),
            "qaredi.com".to_string(),
        ];
        let sources = extract_csp_frame_sources(&hosts, "https://moa.qaredi.com", None, true);
        assert_eq!(sources, vec!["https://www.youtube.com".to_string()]);
        let csp = append_csp_frame_src("default-src 'self'", &sources).unwrap();
        assert_eq!(csp, "default-src 'self'; frame-src https://www.youtube.com");
    }

    #[test]
    fn image_width_and_size_text_match_js_contract() {
        let mut blk = Map::new();
        blk.insert("width_pct".to_string(), json!(65));
        assert_eq!(image_width_class(&blk), "doc-image--p65");
        blk.insert("width_pct".to_string(), json!(63));
        blk.insert("width".to_string(), json!("wide"));
        assert_eq!(image_width_class(&blk), "doc-image--wide");

        assert_eq!(size_text(500), "500 B");
        assert_eq!(size_text(1536), "1.5 KB");
        assert_eq!(size_text(1_887_437), "1.8 MB");
    }
}

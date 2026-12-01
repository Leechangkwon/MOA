use std::collections::HashSet;

use serde_json::{json, Map, Value};

use crate::doc::{
    embed_host, is_external, mention_shape_ok, schema, scheme_ok, uuid4,
};
use crate::doc_render::RenderContext;

/// Escapes Markdown punctuation and HTML `<`/`&` matching `DocMarkdown::escape()`.
pub fn escape_markdown(text: &str) -> String {
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut out = String::with_capacity(normalized.len());
    for ch in normalized.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '\\' | '`' | '*' | '_' | '[' | ']' | '(' | ')' | '~' | '|' | '!' | '#' | '>'
            | '+' | '-' | '=' | '.' => {
                out.push('\\');
                out.push(ch);
            }
            _ => out.push(ch),
        }
    }
    out
}

/// Validates and percent-encodes link targets matching `DocMarkdown::safeHref()`.
pub fn safe_href(href: Option<&str>) -> Option<String> {
    let h = href?;
    if h.is_empty() || h.bytes().any(|b| b <= 0x1f || b == 0x7f || b == b'\\') {
        return None;
    }
    if is_external(h) {
        if !scheme_ok(h) {
            return None;
        }
    } else if h.contains(':') || h.starts_with("//") {
        return None;
    }

    let mut out = String::with_capacity(h.len());
    for ch in h.chars() {
        if ch.is_whitespace() || matches!(ch, '(' | ')' | '<' | '>' | '"' | '`' | '{' | '}' | '|')
        {
            let mut buf = [0u8; 4];
            let encoded = ch.encode_utf8(&mut buf);
            for &b in encoded.as_bytes() {
                out.push_str(&format!("%{b:02X}"));
            }
        } else {
            out.push(ch);
        }
    }
    Some(out)
}

/// Builds a Markdown link `[escaped_label](safe_href)` or plain escaped label if unsafe (`DocMarkdown::link()`).
pub fn markdown_link(label: &str, href: Option<&str>) -> String {
    let esc_label = escape_markdown(label);
    match safe_href(href) {
        Some(safe) => format!("[{esc_label}]({safe})"),
        None => esc_label,
    }
}

/// Converts a block document JSON into Markdown (`DocMarkdown::render()`).
pub fn render_markdown(doc: &Value, ctx: &RenderContext) -> String {
    let blocks = doc
        .get("blocks")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let rendered = render_blocks(blocks, blocks, ctx);
    format!("{}\n", rendered.trim_end())
}

fn render_rich(segments: &[Value], ctx: &RenderContext) -> String {
    let mut out = String::new();
    for seg in segments {
        let Some(seg_obj) = seg.as_object() else {
            continue;
        };
        let Some(text) = seg_obj.get("t").and_then(Value::as_str) else {
            continue;
        };
        let marks = seg_obj.get("m").and_then(Value::as_object);

        if let Some(mention) = marks.and_then(|m| m.get("mention")) {
            let mut label = "@볼 수 없음".to_string();
            let mut href: Option<String> = None;
            if mention_shape_ok(mention) {
                let kind = mention.get("kind").and_then(Value::as_str).unwrap_or("");
                if kind == "date" {
                    let id = mention.get("id").and_then(Value::as_str).unwrap_or("");
                    label = format!("@{id}");
                } else {
                    let key = if kind == "user" {
                        format!("user:{}", mention.get("id").and_then(Value::as_i64).unwrap_or(0))
                    } else {
                        format!(
                            "page:{}",
                            mention.get("id").and_then(Value::as_str).unwrap_or("")
                        )
                    };
                    if let Some(lbl) = ctx.mention_labels.get(&key) {
                        label = format!("@{lbl}");
                        if kind == "page" {
                            let pid = mention.get("id").and_then(Value::as_str).unwrap_or("");
                            let target = ctx.page_href.get(pid).map(String::as_str);
                            if safe_href(target).is_none() {
                                label = "@볼 수 없음".to_string();
                            } else {
                                href = target.map(str::to_string);
                            }
                        }
                    }
                }
            }
            out.push_str(&markdown_link(&label, href.as_deref()));
            continue;
        }

        let mut href: Option<String> = marks
            .and_then(|m| m.get("link"))
            .and_then(|l| l.get("href"))
            .and_then(Value::as_str)
            .map(str::to_string);

        if let Some(ref raw_href) = href {
            if let Some(page_id) = raw_href.strip_prefix("page:") {
                let target = ctx.page_href.get(page_id).map(String::as_str);
                if !scheme_ok(raw_href) || safe_href(target).is_none() {
                    out.push_str(&escape_markdown("볼 수 없는 페이지"));
                    continue;
                }
                href = target.map(str::to_string);
            } else if !scheme_ok(raw_href) {
                href = None;
            }
        }

        let mut part = if marks.and_then(|m| m.get("code")).and_then(Value::as_bool) == Some(true) {
            let code = text.replace("\r\n", " ").replace(['\r', '\n'], " ");
            let max_run = max_backtick_run(&code);
            let fence = "`".repeat(max_run + 1);
            let pad = if code.starts_with('`')
                || code.ends_with('`')
                || (code.starts_with(' ') && code.ends_with(' ') && !code.trim().is_empty())
            {
                " "
            } else {
                ""
            };
            format!("{fence}{pad}{code}{pad}{fence}")
        } else {
            escape_markdown(text)
        };

        if let Some(m_obj) = marks {
            for (mark, delim) in [("strike", "~~"), ("italic", "*"), ("bold", "**")] {
                if m_obj.get(mark).and_then(Value::as_bool) == Some(true) && !part.is_empty() {
                    part = format!("{delim}{part}{delim}");
                }
            }
        }

        match safe_href(href.as_deref()) {
            None => out.push_str(&part),
            Some(safe) => out.push_str(&format!("[{part}]({safe})")),
        }
    }
    out
}

fn max_backtick_run(s: &str) -> usize {
    let mut max_run = 0usize;
    let mut cur = 0usize;
    for b in s.bytes() {
        if b == b'`' {
            cur += 1;
            if cur > max_run {
                max_run = cur;
            }
        } else {
            cur = 0;
        }
    }
    max_run
}

fn indent_lines(text: &str, prefix: &str) -> String {
    let trimmed = text.trim_end();
    format!("{prefix}{}", trimmed.replace('\n', &format!("\n{prefix}")))
}

fn format_bytes_with_commas(n: i64) -> String {
    let s = n.max(0).to_string();
    let bytes = s.as_bytes();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, &b) in bytes.iter().enumerate() {
        if i > 0 && (bytes.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(b as char);
    }
    out
}

fn render_blocks(blocks: &[Value], root: &[Value], ctx: &RenderContext) -> String {
    let mut out = String::new();
    for block_val in blocks {
        let Some(block) = block_val.as_object() else {
            out.push_str("지원하지 않는 블록\n\n");
            continue;
        };
        let Some(btype) = block.get("type").and_then(Value::as_str) else {
            out.push_str("지원하지 않는 블록\n\n");
            continue;
        };
        let text = block
            .get("text")
            .and_then(Value::as_array)
            .map(|a| render_rich(a, ctx))
            .unwrap_or_default();
        let children = block
            .get("children")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let kids = render_blocks(children, root, ctx);
        let caption = block
            .get("caption")
            .and_then(Value::as_array)
            .map(|a| render_rich(a, ctx))
            .unwrap_or_default();

        match btype {
            "synced_source" => out.push_str(&kids),
            "synced_ref" => {
                let sid = block.get("source_id").and_then(Value::as_str).unwrap_or("");
                match ctx.synced.get(sid) {
                    Some(src) => {
                        if let Some(s_blocks) = &src.blocks {
                            out.push_str(&render_blocks(s_blocks, s_blocks, ctx));
                        } else {
                            let msg = if src.message.is_empty() {
                                "볼 수 없는 원본"
                            } else {
                                &src.message
                            };
                            out.push_str(&format!("{}\n\n", escape_markdown(msg)));
                        }
                    }
                    None => out.push_str(&format!("{}\n\n", escape_markdown("볼 수 없는 원본"))),
                }
            }
            "paragraph" => {
                out.push_str(&format!("{text}\n\n{kids}"));
            }
            "heading" => {
                let level = block
                    .get("level")
                    .and_then(Value::as_i64)
                    .map(|l| l.clamp(1, 3) as usize)
                    .unwrap_or(1);
                out.push_str(&format!("{} {text}\n\n{kids}", "#".repeat(level)));
            }
            "bulleted" | "numbered" | "to_do" => {
                let prefix = match btype {
                    "numbered" => "1. ",
                    "to_do" => {
                        if block.get("checked").and_then(Value::as_bool) == Some(true) {
                            "- [x] "
                        } else {
                            "- [ ] "
                        }
                    }
                    _ => "- ",
                };
                let pad = " ".repeat(prefix.len());
                out.push_str(&format!(
                    "{prefix}{}\n",
                    text.replace('\n', &format!("\n{pad}"))
                ));
                if !kids.is_empty() {
                    out.push_str(&format!("{}\n", indent_lines(&kids, &pad)));
                }
                out.push('\n');
            }
            "quote" | "callout" => {
                let icon = if btype == "callout" {
                    block
                        .get("icon")
                        .and_then(Value::as_str)
                        .map(|ic| format!("{} ", escape_markdown(ic)))
                        .unwrap_or_default()
                } else {
                    String::new()
                };
                out.push_str(&format!(
                    "{}\n\n{kids}",
                    indent_lines(&format!("{icon}{text}"), "> ")
                ));
            }
            "divider" => out.push_str("---\n\n"),
            "code" => {
                let code = block.get("code").and_then(Value::as_str).unwrap_or("");
                let fence = "`".repeat(max_backtick_run(code).max(2) + 1);
                let lang = block
                    .get("language")
                    .and_then(Value::as_str)
                    .filter(|l| {
                        !l.is_empty()
                            && l.bytes().all(|b| {
                                matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'+' | b'#' | b'-')
                            })
                    })
                    .unwrap_or("");
                out.push_str(&format!("{fence}{lang}\n{code}\n{fence}\n\n"));
                if !caption.is_empty() {
                    out.push_str(&format!("{caption}\n\n"));
                }
            }
            "toc" => {
                out.push_str(&format!("{}\n", render_headings(root, ctx)));
            }
            "toggle" => {
                out.push_str(&format!("▸ {text}\n\n"));
                if !kids.is_empty() {
                    out.push_str(&format!("{}\n\n", indent_lines(&kids, "    ")));
                }
            }
            "column_list" | "column" => out.push_str(&kids),
            "table" => out.push_str(&format!("{}\n\n", render_table(block, ctx))),
            "child_page" | "link_to_page" => {
                let id = block.get("page_id").and_then(Value::as_str).unwrap_or("");
                let map = if btype == "child_page" {
                    &ctx.child_titles
                } else {
                    &ctx.link_titles
                };
                let entry = map.get(id);
                let href = ctx.page_href.get(id).map(String::as_str);
                match (entry, safe_href(href)) {
                    (Some(ent), Some(_)) => {
                        let icon = match ent.icon.as_deref() {
                            Some(ic) if !ic.is_empty() => format!("{ic} "),
                            _ => String::new(),
                        };
                        out.push_str(&format!(
                            "{}\n\n",
                            markdown_link(&format!("{icon}{}", ent.title), href)
                        ));
                    }
                    _ => out.push_str("볼 수 없는 페이지\n\n"),
                }
            }
            "image" | "file" => {
                let fref = block.get("file_ref").and_then(Value::as_str).unwrap_or("");
                let (is_att, id_part) = if let Some(a) = fref.strip_prefix("att:") {
                    (true, a)
                } else if let Some(t) = fref.strip_prefix("tbox:") {
                    (false, t)
                } else {
                    (false, "")
                };
                let entry = if is_att {
                    ctx.attachment_titles.get(id_part)
                } else {
                    ctx.file_titles.get(id_part)
                };
                let href = if is_att {
                    ctx.attachment_href.get(id_part).map(String::as_str)
                } else {
                    ctx.file_href.get(id_part).map(String::as_str)
                };
                match (entry, safe_href(href)) {
                    (Some(ent), Some(_)) => {
                        let mut label = format!(
                            "{}{}",
                            if btype == "image" { "그림: " } else { "파일: " },
                            ent.name
                        );
                        if btype == "file" {
                            label.push_str(&format!(
                                " ({} B)",
                                format_bytes_with_commas(ent.size)
                            ));
                        }
                        out.push_str(&format!("{}\n\n", markdown_link(&label, href)));
                        if !caption.is_empty() {
                            out.push_str(&format!("{caption}\n\n"));
                        }
                    }
                    _ => out.push_str("볼 수 없는 파일\n\n"),
                }
            }
            "embed" => {
                let url = block.get("url").and_then(Value::as_str).unwrap_or("");
                let host = embed_host(url);
                match host {
                    Some(ref h) if ctx.embeds.hosts.iter().any(|x| x == h) => {
                        out.push_str(&format!(
                            "{}\n\n",
                            markdown_link(&format!("임베드: {h}"), Some(url))
                        ));
                        if !caption.is_empty() {
                            out.push_str(&format!("{caption}\n\n"));
                        }
                    }
                    _ => out.push_str("허용 목록 밖의 임베드\n\n"),
                }
            }
            "db_view" => {
                let bid = block.get("id").and_then(Value::as_str).unwrap_or("");
                let msg = match ctx.db_views.get(bid) {
                    Some(w) => format!("[데이터베이스 보기: {} · {}]", w.title, w.name),
                    None => "[볼 수 없는 데이터베이스]".to_string(),
                };
                out.push_str(&format!("{}\n\n", escape_markdown(&msg)));
            }
            "button" => {
                let lbl = block.get("label").and_then(Value::as_str).unwrap_or("");
                out.push_str(&format!(
                    "{}\n\n",
                    escape_markdown(&format!("[버튼: {lbl}]"))
                ));
            }
            _ => out.push_str("지원하지 않는 블록\n\n"),
        }
    }
    out
}

fn render_headings(blocks: &[Value], ctx: &RenderContext) -> String {
    let mut out = String::new();
    for block in blocks {
        if block.get("type").and_then(Value::as_str) == Some("heading") {
            let level = block
                .get("level")
                .and_then(Value::as_i64)
                .map(|l| l.clamp(1, 3) as usize)
                .unwrap_or(1);
            let rich_text = block
                .get("text")
                .and_then(Value::as_array)
                .map(|a| render_rich(a, ctx))
                .unwrap_or_default();
            out.push_str(&format!(
                "{}- {rich_text}\n",
                "  ".repeat(level.saturating_sub(1))
            ));
        }
        if let Some(ch) = block.get("children").and_then(Value::as_array) {
            out.push_str(&render_headings(ch, ctx));
        }
    }
    out
}

fn escape_unescaped_pipes(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len());
    for (i, &c) in chars.iter().enumerate() {
        if c == '|' && (i == 0 || chars[i - 1] != '\\') {
            out.push_str("\\|");
        } else {
            out.push(c);
        }
    }
    out
}

fn render_table(block: &Map<String, Value>, ctx: &RenderContext) -> String {
    let rows = block
        .get("rows")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    if rows.is_empty() {
        return String::new();
    }
    let columns = rows
        .iter()
        .map(|r| {
            r.get("cells")
                .and_then(Value::as_array)
                .map(Vec::len)
                .unwrap_or(0)
        })
        .max()
        .unwrap_or(1)
        .max(1);

    let mut covered: HashSet<(usize, usize)> = HashSet::new();
    let mut rendered: Vec<String> = Vec::new();
    let mut merged = false;

    for (ri, row) in rows.iter().enumerate() {
        let cells_arr = row
            .get("cells")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let mut cells = Vec::with_capacity(columns);
        for ci in 0..columns {
            if covered.contains(&(ri, ci)) {
                cells.push(String::new());
                continue;
            }
            let cell = cells_arr.get(ci).and_then(Value::as_object);
            let rs = cell
                .and_then(|c| c.get("rowspan"))
                .and_then(Value::as_i64)
                .unwrap_or(1)
                .clamp(1, rows.len() as i64) as usize;
            let cs = cell
                .and_then(|c| c.get("colspan"))
                .and_then(Value::as_i64)
                .unwrap_or(1)
                .clamp(1, columns as i64) as usize;
            if rs > 1 || cs > 1 {
                merged = true;
            }
            for r in ri..(ri + rs).min(rows.len()) {
                for c in ci..(ci + cs).min(columns) {
                    if r != ri || c != ci {
                        covered.insert((r, c));
                    }
                }
            }
            let raw_val = cell
                .and_then(|c| c.get("text"))
                .and_then(Value::as_array)
                .map(|a| render_rich(a, ctx))
                .unwrap_or_default();
            let val = escape_unescaped_pipes(&raw_val).replace(['\r', '\n'], " ");
            cells.push(val);
        }
        rendered.push(format!("| {} |", cells.join(" | ")));
    }

    if block.get("header_row").and_then(Value::as_bool) != Some(true) {
        let empty_row = vec![""; columns];
        rendered.insert(0, format!("| {} |", empty_row.join(" | ")));
    }
    let sep = vec!["---"; columns];
    rendered.insert(1, format!("| {} |", sep.join(" | ")));

    let mut out = rendered.join("\n");
    if merged {
        out.push_str("\n\n합친 칸 있음");
    }
    out
}

// ─── Reverse Conversion: Markdown -> Block Document ──────────────────────────

/// Parses Markdown into a schema-1 block document (`{"schema": 1, "blocks": [...]}`).
pub fn markdown_to_doc(md: &str) -> Value {
    let normalized = md.replace("\r\n", "\n").replace('\r', "\n");
    let lines: Vec<&str> = normalized.split('\n').collect();
    let mut blocks: Vec<Value> = Vec::new();
    let mut i = 0usize;
    let allowed_langs = &schema().languages;

    while i < lines.len() {
        let line = lines[i];
        let trimmed = line.trim();
        if trimmed.is_empty() {
            i += 1;
            continue;
        }

        // Fenced code block
        if trimmed.starts_with("```") {
            let fence_len = trimmed.bytes().take_while(|&b| b == b'`').count().max(3);
            let lang_raw = trimmed[fence_len..].trim();
            let lang = if allowed_langs.iter().any(|l| l == lang_raw) {
                lang_raw
            } else {
                "plain"
            };
            i += 1;
            let mut code_lines = Vec::new();
            while i < lines.len() {
                let l = lines[i];
                let lt = l.trim();
                if lt.starts_with(&"`".repeat(fence_len)) && lt.bytes().all(|b| b == b'`') {
                    i += 1;
                    break;
                }
                code_lines.push(l);
                i += 1;
            }
            blocks.push(json!({
                "id": uuid4(),
                "type": "code",
                "language": lang,
                "code": code_lines.join("\n"),
            }));
            continue;
        }

        // Horizontal rule
        if is_horizontal_rule(trimmed) {
            blocks.push(json!({
                "id": uuid4(),
                "type": "divider",
            }));
            i += 1;
            continue;
        }

        // Headings (#, ##, ###)
        if let Some((level, rest)) = parse_heading_line(line) {
            blocks.push(json!({
                "id": uuid4(),
                "type": "heading",
                "level": level,
                "text": parse_inline_rich(rest),
            }));
            i += 1;
            continue;
        }

        // Blockquote
        if let Some(qrest) = line.strip_prefix("> ").or_else(|| (trimmed == ">").then_some("")) {
            let mut quote_lines = vec![qrest];
            i += 1;
            while i < lines.len() {
                let next = lines[i];
                if let Some(nr) = next
                    .strip_prefix("> ")
                    .or_else(|| (next.trim() == ">").then_some(""))
                {
                    quote_lines.push(nr);
                    i += 1;
                } else {
                    break;
                }
            }
            blocks.push(json!({
                "id": uuid4(),
                "type": "quote",
                "text": parse_inline_rich(&quote_lines.join("\n")),
            }));
            continue;
        }

        // Todo item
        if let Some((checked, rest)) = parse_todo_line(line) {
            blocks.push(json!({
                "id": uuid4(),
                "type": "to_do",
                "checked": checked,
                "text": parse_inline_rich(rest),
            }));
            i += 1;
            continue;
        }

        // Bulleted item
        if let Some(rest) = line.strip_prefix("- ").or_else(|| line.strip_prefix("* ")) {
            blocks.push(json!({
                "id": uuid4(),
                "type": "bulleted",
                "text": parse_inline_rich(rest),
            }));
            i += 1;
            continue;
        }

        // Numbered item
        if let Some(rest) = parse_numbered_line(line) {
            blocks.push(json!({
                "id": uuid4(),
                "type": "numbered",
                "text": parse_inline_rich(rest),
            }));
            i += 1;
            continue;
        }

        // GFM Table
        if trimmed.starts_with('|') && i + 1 < lines.len() && is_table_separator(lines[i + 1]) {
            let header_cells = parse_table_row(trimmed);
            i += 2;
            let mut body_rows = Vec::new();
            while i < lines.len() && lines[i].trim().starts_with('|') {
                body_rows.push(parse_table_row(lines[i].trim()));
                i += 1;
            }
            let col_count = header_cells
                .len()
                .max(body_rows.iter().map(Vec::len).max().unwrap_or(0))
                .clamp(1, 20);
            let mut rows_json = Vec::with_capacity(1 + body_rows.len());
            rows_json.push(build_table_row_json(&header_cells, col_count));
            for br in &body_rows {
                rows_json.push(build_table_row_json(br, col_count));
            }
            blocks.push(json!({
                "id": uuid4(),
                "type": "table",
                "header_row": true,
                "header_col": false,
                "rows": rows_json,
            }));
            continue;
        }

        // Paragraph (collect consecutive plain lines)
        let mut para_lines = vec![line];
        i += 1;
        while i < lines.len() {
            let nxt = lines[i];
            let nt = nxt.trim();
            if nt.is_empty()
                || nt.starts_with("```")
                || is_horizontal_rule(nt)
                || parse_heading_line(nxt).is_some()
                || nxt.starts_with("> ")
                || parse_todo_line(nxt).is_some()
                || nxt.starts_with("- ")
                || nxt.starts_with("* ")
                || parse_numbered_line(nxt).is_some()
                || (nt.starts_with('|') && i + 1 < lines.len() && is_table_separator(lines[i + 1]))
            {
                break;
            }
            para_lines.push(nxt);
            i += 1;
        }
        blocks.push(json!({
            "id": uuid4(),
            "type": "paragraph",
            "text": parse_inline_rich(&para_lines.join("\n")),
        }));
    }

    json!({
        "schema": 1,
        "blocks": blocks,
    })
}

fn is_horizontal_rule(trimmed: &str) -> bool {
    let chars: Vec<char> = trimmed.chars().filter(|c| !c.is_whitespace()).collect();
    chars.len() >= 3 && matches!(chars[0], '-' | '*' | '_') && chars.iter().all(|&c| c == chars[0])
}

fn parse_heading_line(line: &str) -> Option<(i64, &str)> {
    let hashes = line.bytes().take_while(|&b| b == b'#').count();
    if !(1..=6).contains(&hashes) {
        return None;
    }
    let rest = line[hashes..].strip_prefix(' ')?;
    Some((hashes.min(3) as i64, rest))
}

fn parse_todo_line(line: &str) -> Option<(bool, &str)> {
    let rest = line.strip_prefix("- ").or_else(|| line.strip_prefix("* "))?;
    if let Some(body) = rest.strip_prefix("[ ] ") {
        return Some((false, body));
    }
    if let Some(body) = rest.strip_prefix("[x] ").or_else(|| rest.strip_prefix("[X] ")) {
        return Some((true, body));
    }
    None
}

fn parse_numbered_line(line: &str) -> Option<&str> {
    let digits = line.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digits == 0 {
        return None;
    }
    line[digits..].strip_prefix(". ")
}

fn is_table_separator(line: &str) -> bool {
    let t = line.trim();
    if !t.starts_with('|') {
        return false;
    }
    let parts: Vec<&str> = t.trim_matches('|').split('|').collect();
    !parts.is_empty()
        && parts.iter().all(|p| {
            let pt = p.trim();
            !pt.is_empty() && pt.bytes().all(|b| matches!(b, b'-' | b':'))
        })
}

fn parse_table_row(line: &str) -> Vec<String> {
    let trimmed = line.trim().trim_start_matches('|').trim_end_matches('|');
    let mut cells = Vec::new();
    let mut cur = String::new();
    let mut escaped = false;
    for ch in trimmed.chars() {
        if escaped {
            cur.push(ch);
            escaped = false;
        } else if ch == '\\' {
            escaped = true;
        } else if ch == '|' {
            cells.push(cur.trim().to_string());
            cur.clear();
        } else {
            cur.push(ch);
        }
    }
    cells.push(cur.trim().to_string());
    cells
}

fn build_table_row_json(cells: &[String], col_count: usize) -> Value {
    let mut row_cells = Vec::with_capacity(col_count);
    for c in 0..col_count {
        let text = cells.get(c).map(String::as_str).unwrap_or("");
        row_cells.push(json!({ "text": parse_inline_rich(text) }));
    }
    json!({ "cells": row_cells })
}

fn parse_inline_rich(input: &str) -> Vec<Value> {
    if input.is_empty() {
        return Vec::new();
    }
    let mut segs: Vec<Value> = Vec::new();
    let mut buf = String::new();
    let bytes = input.as_bytes();
    let mut i = 0usize;

    let flush_plain = |b: &mut String, out: &mut Vec<Value>| {
        if !b.is_empty() {
            out.push(json!({ "t": std::mem::take(b), "m": {} }));
        }
    };

    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 1 < bytes.len() {
            let next_ch = input[i + 1..].chars().next().unwrap_or('\\');
            buf.push(next_ch);
            i += 1 + next_ch.len_utf8();
            continue;
        }
        if bytes[i] == b'`' {
            if let Some(end_rel) = input[i + 1..].find('`') {
                flush_plain(&mut buf, &mut segs);
                let code = &input[i + 1..i + 1 + end_rel];
                segs.push(json!({ "t": code, "m": { "code": true } }));
                i += 1 + end_rel + 1;
                continue;
            }
        }
        if input[i..].starts_with("**") {
            if let Some(end_rel) = input[i + 2..].find("**") {
                flush_plain(&mut buf, &mut segs);
                let inner = &input[i + 2..i + 2 + end_rel];
                segs.push(json!({ "t": inner, "m": { "bold": true } }));
                i += 2 + end_rel + 2;
                continue;
            }
        }
        if input[i..].starts_with("~~") {
            if let Some(end_rel) = input[i + 2..].find("~~") {
                flush_plain(&mut buf, &mut segs);
                let inner = &input[i + 2..i + 2 + end_rel];
                segs.push(json!({ "t": inner, "m": { "strike": true } }));
                i += 2 + end_rel + 2;
                continue;
            }
        }
        if bytes[i] == b'*' {
            if let Some(end_rel) = input[i + 1..].find('*') {
                flush_plain(&mut buf, &mut segs);
                let inner = &input[i + 1..i + 1 + end_rel];
                segs.push(json!({ "t": inner, "m": { "italic": true } }));
                i += 1 + end_rel + 1;
                continue;
            }
        }
        if bytes[i] == b'[' {
            if let Some(close_br) = input[i + 1..].find("](") {
                let label = &input[i + 1..i + 1 + close_br];
                let after = &input[i + 1 + close_br + 2..];
                if let Some(close_par) = after.find(')') {
                    let href = &after[..close_par];
                    if scheme_ok(href) {
                        flush_plain(&mut buf, &mut segs);
                        segs.push(json!({ "t": label, "m": { "link": { "href": href } } }));
                        i += 1 + close_br + 2 + close_par + 1;
                        continue;
                    }
                }
            }
        }
        let ch = input[i..].chars().next().unwrap_or(' ');
        buf.push(ch);
        i += ch.len_utf8();
    }
    flush_plain(&mut buf, &mut segs);
    segs
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::doc::validate_doc;

    #[test]
    fn renders_markdown_with_escaping_tables_and_links() {
        let doc = json!({
            "schema": 1,
            "blocks": [
                {
                    "id": uuid4(),
                    "type": "heading",
                    "level": 1,
                    "text": [{ "t": "제목", "m": {} }]
                },
                {
                    "id": uuid4(),
                    "type": "paragraph",
                    "text": [
                        { "t": "안녕 ", "m": {} },
                        { "t": "굵게", "m": { "bold": true } },
                        { "t": " ", "m": {} },
                        { "t": "링크", "m": { "link": { "href": "https://example.com/a%20b" } } }
                    ]
                },
                {
                    "id": uuid4(),
                    "type": "to_do",
                    "checked": true,
                    "text": [{ "t": "끝", "m": {} }]
                },
                {
                    "id": uuid4(),
                    "type": "table",
                    "header_row": true,
                    "header_col": false,
                    "rows": [
                        { "cells": [{ "text": [{ "t": "A|B", "m": {} }] }, { "text": [{ "t": "C", "m": {} }] }] },
                        { "cells": [{ "text": [{ "t": "1", "m": {} }] }, { "text": [{ "t": "2", "m": {} }] }] }
                    ]
                }
            ]
        });
        let md = render_markdown(&doc, &RenderContext::default());
        assert!(md.contains("# 제목"));
        assert!(md.contains("안녕 **굵게** [링크](https://example.com/a%20b)"));
        assert!(md.contains("- [x] 끝"));
        assert!(md.contains(r"| A\|B | C |"));
        assert!(md.contains("| --- | --- |"));
    }

    #[test]
    fn safe_href_blocks_dangerous_schemes_and_encodes_spaces() {
        assert_eq!(safe_href(Some("javascript:alert(1)")), None);
        assert_eq!(safe_href(Some("//evil.com/path")), None);
        assert_eq!(
            safe_href(Some("01-page.md")),
            Some("01-page.md".to_string())
        );
        assert_eq!(
            safe_href(Some("https://example.com/q(1) test")),
            None
        );
        assert_eq!(
            safe_href(Some("https://example.com/q(1)")),
            Some("https://example.com/q%281%29".to_string())
        );
    }

    #[test]
    fn markdown_to_doc_produces_valid_schema_doc() {
        let md = "# 제목\n\n본문 **굵게** *기울임* `코드` [링크](https://example.com)\n\n- [ ] 할 일\n- [x] 완료\n\n> 인용\n\n```rust\nfn main() {}\n```\n\n---\n\n| 열1 | 열2 |\n| --- | --- |\n| 값1 | 값2 |\n";
        let doc = markdown_to_doc(md);
        let res = validate_doc(&doc, 10);
        assert!(res.ok, "validation failed: {:?}", res.errors);
        let roundtrip = render_markdown(&doc, &RenderContext::default());
        assert!(roundtrip.contains("# 제목"));
        assert!(roundtrip.contains("**굵게**"));
        assert!(roundtrip.contains("- [ ] 할 일"));
        assert!(roundtrip.contains("- [x] 완료"));
        assert!(roundtrip.contains("```rust"));
        assert!(roundtrip.contains("| 열1 | 열2 |"));
    }
}

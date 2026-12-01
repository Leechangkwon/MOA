use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use chrono::NaiveDate;
use moa_core::search_text::index_text;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use uuid::Uuid;

const SCHEMA_JSON: &str = include_str!("../../../../public/assets/community/doc-schema.json");

pub const MAX_ERRORS: usize = 50;
pub const PLAIN_TEXT_MAX: usize = 200_000;
pub const MENTIONS_MAX: usize = 200;
pub const MENTION_USER_ID_MAX: i64 = 9_007_199_254_740_992;

const TEMPLATE_DROP: [&str; 5] = ["image", "file", "child_page", "button", "db_view"];

#[derive(Debug, Clone, Deserialize)]
pub struct BlockCommonSchema {
    pub align: Vec<String>,
    pub size: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct DocSchema {
    pub schema: i64,
    pub limits: HashMap<String, usize>,
    pub colors: Vec<String>,
    pub color_suffix_bg: String,
    pub marks: Map<String, Value>,
    pub link_schemes: Vec<String>,
    pub block_common: BlockCommonSchema,
    pub blocks: Map<String, Value>,
    pub children_allowed: Vec<String>,
    pub stage: HashMap<String, Vec<String>>,
    pub stage_marks: HashMap<String, Vec<String>>,
    pub languages: Vec<String>,
    pub reasons: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ValidationError {
    pub path: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ValidationResult {
    pub ok: bool,
    pub errors: Vec<ValidationError>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlockExcerpt {
    pub block_id: String,
    pub block_type: String,
    pub ord: usize,
    pub excerpt: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PageLinkRef {
    pub from_block_id: String,
    pub to_page_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TodoItem {
    pub block_id: String,
    pub checked: bool,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(untagged)]
pub enum MentionId {
    User(i64),
    Text(String),
}

impl MentionId {
    pub fn as_key_part(&self) -> String {
        match self {
            Self::User(id) => id.to_string(),
            Self::Text(s) => s.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct MentionRef {
    pub kind: String,
    pub id: MentionId,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocExtract {
    pub plain_text: String,
    pub blocks: Vec<BlockExcerpt>,
    pub links: Vec<PageLinkRef>,
    pub child_pages: Vec<String>,
    pub todos: Vec<TodoItem>,
    pub files: Vec<String>,
    pub atts: Vec<String>,
    pub embeds: Vec<String>,
    pub palette_names: Vec<String>,
    pub mentions: Vec<MentionRef>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChecklistSummary {
    pub total: usize,
    pub checked: usize,
    pub unchecked: usize,
    pub items: Vec<TodoItem>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlockDiffEntry {
    pub block_id: String,
    pub block_type: String,
    pub excerpt: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocDiff {
    pub added: Vec<BlockDiffEntry>,
    pub removed: Vec<BlockDiffEntry>,
    pub modified: Vec<BlockDiffEntry>,
    pub unchanged_count: usize,
    pub summary: String,
}

static SCHEMA_CACHE: OnceLock<DocSchema> = OnceLock::new();

/// Loads and caches the canonical `doc-schema.json` specification.
pub fn schema() -> &'static DocSchema {
    SCHEMA_CACHE.get_or_init(|| {
        serde_json::from_str::<DocSchema>(SCHEMA_JSON)
            .expect("embedded doc-schema.json must be valid")
    })
}

/// Returns a limit from `doc-schema.json` (`Doc::limit()`).
pub fn limit(key: &str) -> Option<usize> {
    schema().limits.get(key).copied()
}

/// Allowed block types up to and including `stage` (`Doc::typesForStage()`).
pub fn types_for_stage(stage: i32) -> Vec<String> {
    let mut out = Vec::new();
    for (k, types) in &schema().stage {
        if let Ok(s_num) = k.parse::<i32>() {
            if s_num <= stage {
                for t in types {
                    out.push(t.clone());
                }
            }
        }
    }
    out
}

/// Allowed mark names up to and including `stage` (`Doc::marksForStage()`).
pub fn marks_for_stage(stage: i32) -> Vec<String> {
    let mut out = Vec::new();
    for (k, marks) in &schema().stage_marks {
        if let Ok(s_num) = k.parse::<i32>() {
            if s_num <= stage {
                for m in marks {
                    out.push(m.clone());
                }
            }
        }
    }
    out
}

/// Built-in 18 color values (9 foreground + 9 `_bg`, `Doc::colorValues()`).
pub fn color_values() -> Vec<String> {
    let s = schema();
    let mut out = Vec::with_capacity(s.colors.len() * 2);
    for c in &s.colors {
        out.push(c.clone());
        out.push(format!("{c}{}", s.color_suffix_bg));
    }
    out
}

/// Returns true iff `name` matches `[a-z0-9-]{1,20}` and does not end with `-bg` (`Doc::isPaletteName()`).
pub fn is_palette_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 20
        && !name.ends_with("-bg")
        && name
            .bytes()
            .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'-'))
}

/// Returns true iff `value` is `pal:<name>` or `pal:<name>_bg` (`Doc::isPaletteColor()`).
pub fn is_palette_color(value: &str) -> bool {
    palette_name(value).is_some()
}

/// Extracts `<name>` from `pal:<name>` or `pal:<name>_bg` (`Doc::paletteName()`).
pub fn palette_name(value: &str) -> Option<&str> {
    let rest = value.strip_prefix("pal:")?;
    let core = rest.strip_suffix("_bg").unwrap_or(rest);
    if is_palette_name(core) {
        Some(core)
    } else {
        None
    }
}

fn color_ok(value: &str, allowed_colors: &[String]) -> bool {
    allowed_colors.iter().any(|c| c == value) || is_palette_color(value)
}

/// Checks lowercase UUID (`8-4-4-4-12`, `[0-9a-f]`).
pub fn is_uuid_lower(s: &str) -> bool {
    if s.len() != 36 {
        return false;
    }
    let bytes = s.as_bytes();
    for (i, &b) in bytes.iter().enumerate() {
        if matches!(i, 8 | 13 | 18 | 23) {
            if b != b'-' {
                return false;
            }
        } else if !matches!(b, b'0'..=b'9' | b'a'..=b'f') {
            return false;
        }
    }
    true
}

/// Checks lowercase UUIDv4 (`Doc::walk` id rule).
pub fn is_uuid_v4_lower(s: &str) -> bool {
    if !is_uuid_lower(s) {
        return false;
    }
    let bytes = s.as_bytes();
    bytes[14] == b'4' && matches!(bytes[19], b'8' | b'9' | b'a' | b'b')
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

fn has_control_except(s: &str, allow_newline: bool, allow_tab: bool) -> bool {
    s.chars().any(|c| {
        if c == '\n' && allow_newline {
            return false;
        }
        if c == '\t' && allow_tab {
            return false;
        }
        c.is_control()
    })
}

struct WalkState {
    count: usize,
    db_views: usize,
    synced_source: usize,
    synced_ref: usize,
    ids: HashSet<String>,
    source_ids: HashSet<String>,
    types: Vec<String>,
    marks: Vec<String>,
    colors: Vec<String>,
    parent_type: Option<String>,
    in_column: usize,
    in_synced: usize,
    errors: Vec<ValidationError>,
}

impl WalkState {
    fn add(&mut self, path: impl AsRef<str>, reason: &str) {
        if self.errors.len() < MAX_ERRORS {
            self.errors.push(ValidationError {
                path: path.as_ref().to_string(),
                reason: reason.to_string(),
            });
        }
    }
}

/// Validates a block document JSON value against `doc-schema.json` at `stage` (`Doc::validate()`).
pub fn validate_doc(doc: &Value, stage: i32) -> ValidationResult {
    let s = schema();
    let max_bytes = s.limits.get("doc_bytes").copied().unwrap_or(1_048_576);
    let mut errors = Vec::new();

    let Ok(encoded) = serde_json::to_string(doc) else {
        errors.push(ValidationError {
            path: String::new(),
            reason: "bad_encoding".to_string(),
        });
        return ValidationResult { ok: false, errors };
    };
    if encoded.len() > max_bytes {
        errors.push(ValidationError {
            path: String::new(),
            reason: "too_large".to_string(),
        });
        return ValidationResult { ok: false, errors };
    }

    let Some(obj) = doc.as_object() else {
        errors.push(ValidationError {
            path: String::new(),
            reason: "not_object".to_string(),
        });
        return ValidationResult { ok: false, errors };
    };

    if obj.len() != 2 || !obj.contains_key("schema") || !obj.contains_key("blocks") {
        for k in obj.keys() {
            if k != "schema" && k != "blocks" && errors.len() < MAX_ERRORS {
                errors.push(ValidationError {
                    path: k.clone(),
                    reason: "unknown_key".to_string(),
                });
            }
        }
        for req in ["schema", "blocks"] {
            if !obj.contains_key(req) && errors.len() < MAX_ERRORS {
                errors.push(ValidationError {
                    path: req.to_string(),
                    reason: "missing_key".to_string(),
                });
            }
        }
        return ValidationResult { ok: false, errors };
    }

    if obj.get("schema").and_then(Value::as_i64) != Some(s.schema) {
        errors.push(ValidationError {
            path: "schema".to_string(),
            reason: "bad_schema".to_string(),
        });
        return ValidationResult { ok: false, errors };
    }

    let Some(blocks) = obj.get("blocks").and_then(Value::as_array) else {
        errors.push(ValidationError {
            path: "blocks".to_string(),
            reason: "not_array".to_string(),
        });
        return ValidationResult { ok: false, errors };
    };

    let mut state = WalkState {
        count: 0,
        db_views: 0,
        synced_source: 0,
        synced_ref: 0,
        ids: HashSet::new(),
        source_ids: HashSet::new(),
        types: types_for_stage(stage),
        marks: marks_for_stage(stage),
        colors: color_values(),
        parent_type: None,
        in_column: 0,
        in_synced: 0,
        errors,
    };

    walk(blocks, "blocks", 1, stage, &mut state, s);
    ValidationResult {
        ok: state.errors.is_empty(),
        errors: state.errors,
    }
}

fn count_blocks_value(v: Option<&Value>) -> usize {
    let Some(arr) = v.and_then(Value::as_array) else {
        return 0;
    };
    let mut n = 0;
    for item in arr {
        if let Some(obj) = item.as_object() {
            n += 1 + count_blocks_value(obj.get("children"));
        }
    }
    n
}

fn walk(
    list: &[Value],
    path: &str,
    depth: usize,
    stage: i32,
    state: &mut WalkState,
    s: &DocSchema,
) {
    let max_depth = s.limits.get("depth").copied().unwrap_or(10);
    let max_blocks = s.limits.get("blocks").copied().unwrap_or(3000);
    if depth > max_depth {
        state.add(path, "too_deep");
        return;
    }

    for (i, block_val) in list.iter().enumerate() {
        let p = format!("{path}[{i}]");
        state.count += 1;
        if state.count > max_blocks {
            state.add(&p, "too_many_blocks");
            return;
        }

        let Some(block) = block_val.as_object() else {
            state.add(&p, "not_object");
            continue;
        };

        let Some(btype) = block.get("type").and_then(Value::as_str) else {
            state.add(format!("{p}.type"), "missing_key");
            continue;
        };

        let Some(spec_val) = s.blocks.get(btype) else {
            state.add(format!("{p}.type"), "unknown_type");
            continue;
        };
        if !state.types.iter().any(|t| t == btype) {
            state.add(format!("{p}.type"), "type_not_in_stage");
            continue;
        }

        if btype == "column" && state.parent_type.as_deref() != Some("column_list") {
            state.add(format!("{p}.type"), "column_outside_list");
            continue;
        }
        if state.parent_type.as_deref() == Some("column_list") && btype != "column" {
            state.add(format!("{p}.type"), "column_list_child");
            continue;
        }
        if btype == "column_list" && state.in_column > 0 {
            state.add(format!("{p}.type"), "nested_columns");
            continue;
        }

        if btype == "db_view" {
            state.db_views += 1;
            if state.db_views > 12 {
                state.add(&p, "too_many_db_views");
            }
        }

        if btype == "synced_source" || btype == "synced_ref" {
            let count = if btype == "synced_source" {
                state.synced_source += 1;
                if let Some(sid) = block.get("source_id").and_then(Value::as_str) {
                    if !state.source_ids.insert(sid.to_string()) {
                        state.add(&p, "duplicate_id");
                    }
                }
                state.synced_source
            } else {
                state.synced_ref += 1;
                state.synced_ref
            };
            if count > 20 {
                state.add(&p, "too_many_blocks");
            }
            if state.in_synced > 0 {
                state.add(&p, "bad_ref");
            }
            if btype == "synced_source" && count_blocks_value(block.get("children")) > 200 {
                state.add(&p, "too_many_blocks");
            }
        }

        let Some(spec) = spec_val.as_object() else {
            continue;
        };

        let mut required: Vec<&str> = vec!["type", "id"];
        let mut optional: Vec<&str> = vec!["color", "align", "size"];
        for (field_name, shape) in spec {
            let is_opt = shape
                .as_str()
                .is_some_and(|st| st.ends_with('?'));
            if is_opt {
                optional.push(field_name.as_str());
            } else {
                required.push(field_name.as_str());
            }
        }

        for k in block.keys() {
            if !required.contains(&k.as_str()) && !optional.contains(&k.as_str()) {
                state.add(format!("{p}.{k}"), "unknown_key");
            }
        }
        for &req in &required {
            if !block.contains_key(req) {
                state.add(format!("{p}.{req}"), "missing_key");
            }
        }

        match block.get("id").and_then(Value::as_str) {
            Some(id) if is_uuid_v4_lower(id) => {
                if !state.ids.insert(id.to_string()) {
                    state.add(format!("{p}.id"), "duplicate_id");
                }
            }
            _ => {
                state.add(format!("{p}.id"), "bad_id");
            }
        }

        if let Some(col) = block.get("color") {
            if !col.is_null() {
                match col.as_str() {
                    None => state.add(format!("{p}.color"), "bad_type"),
                    Some(cs) if !color_ok(cs, &state.colors) => {
                        state.add(format!("{p}.color"), "not_in_palette");
                    }
                    _ => {}
                }
            }
        }

        if let Some(align_val) = block.get("align") {
            if !align_val
                .as_str()
                .is_some_and(|a| s.block_common.align.iter().any(|x| x == a))
            {
                state.add(format!("{p}.align"), "bad_value");
            }
        }
        if let Some(size_val) = block.get("size") {
            if !size_val
                .as_str()
                .is_some_and(|sz| s.block_common.size.iter().any(|x| x == sz))
            {
                state.add(format!("{p}.size"), "bad_value");
            }
        }

        for (field_name, shape) in spec {
            if let Some(val) = block.get(field_name) {
                validate_field(
                    val,
                    &format!("{p}.{field_name}"),
                    field_name,
                    shape,
                    btype,
                    depth,
                    stage,
                    state,
                    s,
                );
            }
        }

        if btype == "table" {
            if let (Some(col_widths), Some(first_cells)) = (
                block.get("col_widths").and_then(Value::as_array),
                block
                    .get("rows")
                    .and_then(Value::as_array)
                    .and_then(|rows| rows.first())
                    .and_then(|r| r.get("cells"))
                    .and_then(Value::as_array),
            ) {
                if col_widths.len() != first_cells.len() {
                    state.add(format!("{p}.col_widths"), "bad_value");
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn validate_field(
    value: &Value,
    p: &str,
    field: &str,
    shape: &Value,
    btype: &str,
    depth: usize,
    stage: i32,
    state: &mut WalkState,
    s: &DocSchema,
) {
    if field == "children" {
        let Some(arr) = value.as_array() else {
            state.add(p, "not_array");
            return;
        };
        if btype == "column_list" {
            if !(2..=3).contains(&arr.len()) {
                state.add(p, "bad_value");
                return;
            }
        } else if !s.children_allowed.iter().any(|t| t == btype) {
            state.add(p, "children_not_allowed");
            return;
        }
        let prev_parent = state.parent_type.replace(btype.to_string());
        if btype == "column" {
            state.in_column += 1;
        }
        if btype == "synced_source" {
            state.in_synced += 1;
        }
        walk(arr, p, depth + 1, stage, state, s);
        if btype == "synced_source" {
            state.in_synced -= 1;
        }
        if btype == "column" {
            state.in_column -= 1;
        }
        state.parent_type = prev_parent;
        return;
    }

    if field == "rows" && btype == "table" {
        validate_table_rows(value, p, stage, state, s);
        return;
    }

    if let Some(allowed_list) = shape.as_array() {
        if !allowed_list.iter().any(|item| item == value) {
            state.add(p, "bad_value");
        }
        return;
    }

    let shape_str = shape.as_str().unwrap_or("");
    let base = shape_str.strip_suffix('?').unwrap_or(shape_str);

    match base {
        "view-id" => {
            let ok = value.as_str().is_some_and(|v| {
                v.len() == 9
                    && v.starts_with('v')
                    && v.as_bytes()[1..]
                        .iter()
                        .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
            });
            if !ok {
                state.add(p, "bad_id");
            }
        }
        "button-label" => {
            let ok = value.as_str().is_some_and(|v| {
                !v.chars().any(is_unicode_c)
                    && v.trim().chars().count() >= 1
                    && v.chars().count() <= 30
            });
            if !ok {
                state.add(p, "bad_value");
            }
        }
        "richtext" => validate_richtext(value, p, state, s),
        "bool" => {
            if !value.is_boolean() {
                state.add(p, "bad_type");
            }
        }
        "int" => {
            if !value.as_i64().is_some_and(|n| (0..=1_000_000).contains(&n)) {
                state.add(p, "bad_value");
            }
        }
        "string" => {
            let Some(txt) = value.as_str() else {
                state.add(p, "bad_type");
                return;
            };
            let max_code = s.limits.get("code_chars").copied().unwrap_or(50_000);
            if txt.chars().count() > max_code {
                state.add(p, "too_long");
                return;
            }
            if has_control_except(txt, true, true) {
                state.add(p, "control_char");
            }
        }
        "lang" => {
            if !value
                .as_str()
                .is_some_and(|v| s.languages.iter().any(|l| l == v))
            {
                state.add(p, "bad_value");
            }
        }
        "uuid" => {
            let Some(txt) = value.as_str() else {
                state.add(p, "bad_type");
                return;
            };
            if !is_uuid_lower(txt) {
                state.add(p, "bad_id");
            }
        }
        "emoji|icon" => {
            let Some(txt) = value.as_str() else {
                state.add(p, "bad_type");
                return;
            };
            let max_icon = s.limits.get("icon_chars").copied().unwrap_or(8);
            let len = txt.chars().count();
            if len < 1 || len > max_icon {
                state.add(p, "too_long");
                return;
            }
            if txt.chars().any(is_unicode_c) {
                state.add(p, "control_char");
            }
        }
        "tbox-ref" => {
            let Some(txt) = value.as_str() else {
                state.add(p, "bad_type");
                return;
            };
            if !txt.strip_prefix("tbox:").is_some_and(is_uuid_lower) {
                state.add(p, "bad_ref");
            }
        }
        "tbox-ref|att-ref" => {
            let Some(txt) = value.as_str() else {
                state.add(p, "bad_type");
                return;
            };
            let ok = txt
                .strip_prefix("tbox:")
                .or_else(|| txt.strip_prefix("att:"))
                .is_some_and(is_uuid_lower);
            if !ok {
                state.add(p, "bad_ref");
            }
        }
        "pct5" => {
            let ok = value
                .as_i64()
                .is_some_and(|n| (10..=100).contains(&n) && n % 5 == 0);
            if !ok {
                state.add(p, "bad_value");
            }
        }
        "int[]" => {
            let max_cols = s.limits.get("table_cols").copied().unwrap_or(20);
            let Some(arr) = value.as_array() else {
                state.add(p, "bad_value");
                return;
            };
            if arr.len() > max_cols {
                state.add(p, "bad_value");
                return;
            }
            for item in arr {
                if !item.as_i64().is_some_and(|w| (40..=2000).contains(&w)) {
                    state.add(p, "bad_value");
                    return;
                }
            }
        }
        "url" => {
            let Some(txt) = value.as_str() else {
                state.add(p, "bad_type");
                return;
            };
            let max_href = s.limits.get("href_chars").copied().unwrap_or(2048);
            if txt.len() > max_href {
                state.add(p, "too_long");
                return;
            }
            if txt
                .bytes()
                .any(|b| b <= 0x20 || b == 0x7f)
            {
                state.add(p, "control_char");
                return;
            }
            if !txt.starts_with("https://") {
                state.add(p, "bad_scheme");
                return;
            }
            if embed_host(txt).is_none() {
                state.add(p, "bad_host");
            }
        }
        _ => state.add(p, "bad_value"),
    }
}

fn validate_table_rows(
    value: &Value,
    p: &str,
    stage: i32,
    state: &mut WalkState,
    s: &DocSchema,
) {
    let max_rows = s.limits.get("table_rows").copied().unwrap_or(200);
    let max_cols = s.limits.get("table_cols").copied().unwrap_or(20);
    let Some(rows) = value.as_array() else {
        state.add(p, "bad_value");
        return;
    };
    if rows.is_empty() || rows.len() > max_rows {
        state.add(p, "bad_value");
        return;
    }

    let mut width: Option<usize> = None;
    let mut spans: Vec<Vec<(i64, i64, bool)>> = Vec::with_capacity(rows.len());

    for (r, row_val) in rows.iter().enumerate() {
        let rp = format!("{p}[{r}]");
        let Some(row) = row_val.as_object() else {
            state.add(&rp, "bad_value");
            return;
        };
        if !row.contains_key("cells")
            || row.keys().any(|k| k != "cells" && k != "color")
        {
            state.add(&rp, "bad_value");
            return;
        }
        if let Some(col) = row.get("color") {
            if !col.is_null()
                && !col
                    .as_str()
                    .is_some_and(|cs| color_ok(cs, &state.colors))
            {
                state.add(format!("{rp}.color"), "not_in_palette");
            }
        }
        let Some(cells) = row.get("cells").and_then(Value::as_array) else {
            state.add(format!("{rp}.cells"), "bad_value");
            return;
        };
        if cells.is_empty() || cells.len() > max_cols {
            state.add(format!("{rp}.cells"), "bad_value");
            return;
        }
        match width {
            None => width = Some(cells.len()),
            Some(w) if cells.len() != w => {
                state.add(format!("{rp}.cells"), "ragged_row");
                return;
            }
            _ => {}
        }

        let mut row_spans = Vec::with_capacity(cells.len());
        for (c, cell_val) in cells.iter().enumerate() {
            let cp = format!("{rp}.cells[{c}]");
            let Some(cell) = cell_val.as_object() else {
                state.add(&cp, "bad_value");
                return;
            };
            if !cell.contains_key("text")
                || cell
                    .keys()
                    .any(|k| !matches!(k.as_str(), "text" | "color" | "rowspan" | "colspan"))
            {
                state.add(&cp, "bad_value");
                return;
            }
            for span_key in ["rowspan", "colspan"] {
                if let Some(sv) = cell.get(span_key) {
                    if sv.as_i64() == Some(1) {
                        continue;
                    }
                    if stage < 6 {
                        state.add(format!("{cp}.{span_key}"), "merge_not_in_stage");
                    } else if !sv.as_i64().is_some_and(|n| (1..=20).contains(&n)) {
                        state.add(format!("{cp}.{span_key}"), "bad_value");
                    }
                }
            }
            let rs = cell.get("rowspan").and_then(Value::as_i64).unwrap_or(1);
            let cs = cell.get("colspan").and_then(Value::as_i64).unwrap_or(1);
            let empty_text = cell
                .get("text")
                .and_then(Value::as_array)
                .is_some_and(|arr| arr.is_empty());
            row_spans.push((rs, cs, empty_text));

            if let Some(col) = cell.get("color") {
                if !col.is_null()
                    && !col
                        .as_str()
                        .is_some_and(|cs_str| color_ok(cs_str, &state.colors))
                {
                    state.add(format!("{cp}.color"), "not_in_palette");
                }
            }
            if let Some(text_val) = cell.get("text") {
                validate_richtext(text_val, &format!("{cp}.text"), state, s);
            }
        }
        spans.push(row_spans);
    }

    if stage >= 6 {
        if let Some(w) = width {
            let rows_n = spans.len();
            let mut covered: HashSet<(usize, usize)> = HashSet::new();
            for (r, cells) in spans.iter().enumerate() {
                for (c, &(rs, cs, empty)) in cells.iter().enumerate() {
                    if covered.contains(&(r, c)) {
                        if !empty || rs != 1 || cs != 1 {
                            state.add(format!("{p}[{r}].cells[{c}]"), "merge_overlap");
                            return;
                        }
                        continue;
                    }
                    if rs == 1 && cs == 1 {
                        continue;
                    }
                    let rs_u = usize::try_from(rs).unwrap_or(usize::MAX);
                    let cs_u = usize::try_from(cs).unwrap_or(usize::MAX);
                    if r.saturating_add(rs_u) > rows_n || c.saturating_add(cs_u) > w {
                        state.add(format!("{p}[{r}].cells[{c}]"), "merge_out_of_table");
                        return;
                    }
                    for y in r..(r + rs_u) {
                        for x in c..(c + cs_u) {
                            if y == r && x == c {
                                continue;
                            }
                            if !covered.insert((y, x)) {
                                state.add(format!("{p}[{r}].cells[{c}]"), "merge_overlap");
                                return;
                            }
                        }
                    }
                }
            }
        }
    }
}

fn validate_richtext(value: &Value, p: &str, state: &mut WalkState, s: &DocSchema) {
    let max_segs = s.limits.get("segments_per_text").copied().unwrap_or(100);
    let max_chars = s.limits.get("segment_chars").copied().unwrap_or(2000);
    let Some(arr) = value.as_array() else {
        state.add(p, "not_array");
        return;
    };
    if arr.len() > max_segs {
        state.add(p, "too_many_segments");
        return;
    }

    for (i, seg_val) in arr.iter().enumerate() {
        let sp = format!("{p}[{i}]");
        let Some(seg) = seg_val.as_object() else {
            state.add(&sp, "not_object");
            continue;
        };
        for k in seg.keys() {
            if k != "t" && k != "m" {
                state.add(format!("{sp}.{k}"), "unknown_key");
            }
        }
        let seg_text = match seg.get("t") {
            None => {
                state.add(format!("{sp}.t"), "missing_key");
                None
            }
            Some(tv) => match tv.as_str() {
                None => {
                    state.add(format!("{sp}.t"), "bad_type");
                    None
                }
                Some(txt) => {
                    if txt.chars().count() > max_chars {
                        state.add(format!("{sp}.t"), "too_long");
                    } else if has_control_except(txt, true, false) {
                        state.add(format!("{sp}.t"), "control_char");
                    }
                    Some(txt)
                }
            },
        };

        let Some(m_val) = seg.get("m") else {
            state.add(format!("{sp}.m"), "missing_key");
            continue;
        };
        if let Some(arr) = m_val.as_array() {
            if !arr.is_empty() {
                state.add(format!("{sp}.m"), "not_object");
            }
            continue;
        }
        let Some(marks) = m_val.as_object() else {
            state.add(format!("{sp}.m"), "not_object");
            continue;
        };
        validate_marks(marks, &format!("{sp}.m"), state, s, seg_text);
    }
}

fn validate_marks(
    marks: &Map<String, Value>,
    p: &str,
    state: &mut WalkState,
    s: &DocSchema,
    seg_text: Option<&str>,
) {
    let with_link = marks.contains_key("link");
    for (key, value) in marks {
        let mp = format!("{p}.{key}");
        if !s.marks.contains_key(key) {
            state.add(&mp, "unknown_mark");
            continue;
        }
        if !state.marks.iter().any(|m| m == key) {
            state.add(&mp, "mark_not_in_stage");
            continue;
        }
        match key.as_str() {
            "color" => match value.as_str() {
                None => state.add(&mp, "bad_type"),
                Some(cs) if !color_ok(cs, &state.colors) => state.add(&mp, "not_in_palette"),
                _ => {}
            },
            "link" => {
                let Some(link_obj) = value.as_object() else {
                    state.add(&mp, "not_object");
                    continue;
                };
                for k in link_obj.keys() {
                    if k != "href" {
                        state.add(format!("{mp}.{k}"), "unknown_key");
                    }
                }
                let Some(href_val) = link_obj.get("href") else {
                    state.add(format!("{mp}.href"), "missing_key");
                    continue;
                };
                validate_href(href_val, &format!("{mp}.href"), state, s);
            }
            "mention" => validate_mention(value, &mp, state, s, seg_text, with_link),
            _ => {
                if !value.is_boolean() {
                    state.add(&mp, "bad_type");
                }
            }
        }
    }
}

fn validate_mention(
    value: &Value,
    mp: &str,
    state: &mut WalkState,
    s: &DocSchema,
    seg_text: Option<&str>,
    with_link: bool,
) {
    let Some(obj) = value.as_object() else {
        state.add(mp, "not_object");
        return;
    };
    for k in obj.keys() {
        if k != "kind" && k != "id" {
            state.add(mp, "unknown_key");
            return;
        }
    }
    let (Some(kind_val), Some(id_val)) = (obj.get("kind"), obj.get("id")) else {
        state.add(mp, "missing_key");
        return;
    };
    let Some(kind) = kind_val.as_str() else {
        state.add(mp, "bad_type");
        return;
    };
    let allowed_kinds = s
        .marks
        .get("mention")
        .and_then(|m| m.get("kind"))
        .and_then(Value::as_array);
    if !allowed_kinds.is_some_and(|arr| arr.iter().any(|k| k.as_str() == Some(kind))) {
        state.add(mp, "bad_value");
        return;
    }
    if kind == "user" {
        let Some(uid) = id_val.as_i64() else {
            state.add(mp, "bad_type");
            return;
        };
        if !is_mention_user_id(uid) {
            state.add(mp, "bad_value");
            return;
        }
    } else {
        let Some(id_str) = id_val.as_str() else {
            state.add(mp, "bad_type");
            return;
        };
        let ok = if kind == "page" {
            is_mention_page_id(id_str)
        } else {
            is_mention_date(id_str)
        };
        if !ok {
            state.add(mp, "bad_value");
            return;
        }
    }
    if seg_text != Some("@") || with_link {
        state.add(mp, "bad_value");
    }
}

pub fn is_mention_user_id(id: i64) -> bool {
    (1..=MENTION_USER_ID_MAX).contains(&id)
}

pub fn is_mention_page_id(id: &str) -> bool {
    is_uuid_lower(id)
}

pub fn is_mention_date(id: &str) -> bool {
    let b = id.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return false;
    }
    if !b
        .iter()
        .enumerate()
        .all(|(i, c)| i == 4 || i == 7 || c.is_ascii_digit())
    {
        return false;
    }
    let Ok(y) = id[0..4].parse::<i32>() else {
        return false;
    };
    let Ok(m) = id[5..7].parse::<u32>() else {
        return false;
    };
    let Ok(d) = id[8..10].parse::<u32>() else {
        return false;
    };
    (1900..=2100).contains(&y) && NaiveDate::from_ymd_opt(y, m, d).is_some()
}

pub fn mention_shape_ok(value: &Value) -> bool {
    let Some(obj) = value.as_object() else {
        return false;
    };
    if obj.len() != 2 {
        return false;
    }
    let (Some(kind), Some(id)) = (obj.get("kind").and_then(Value::as_str), obj.get("id")) else {
        return false;
    };
    match kind {
        "user" => id.as_i64().is_some_and(is_mention_user_id),
        "page" => id.as_str().is_some_and(is_mention_page_id),
        "date" => id.as_str().is_some_and(is_mention_date),
        _ => false,
    }
}

fn validate_href(href: &Value, p: &str, state: &mut WalkState, s: &DocSchema) {
    let Some(txt) = href.as_str() else {
        state.add(p, "bad_type");
        return;
    };
    let max_href = s.limits.get("href_chars").copied().unwrap_or(2048);
    if txt.len() > max_href {
        state.add(p, "too_long");
        return;
    }
    if txt.bytes().any(|b| b <= 0x1f || b == 0x7f) {
        state.add(p, "control_char");
        return;
    }
    if !scheme_ok(txt) {
        state.add(p, "bad_scheme");
    }
}

/// Checks allowed link schemes (`https`, `http`, `mailto`, `page`) matching `Doc::schemeOk()`.
pub fn scheme_ok(href: &str) -> bool {
    let schemes = &schema().link_schemes;
    if schemes.iter().any(|x| x == "https") {
        if let Some(rest) = href.strip_prefix("https://") {
            let host = rest.split(['/', '?', '#']).next().unwrap_or("");
            if !host.is_empty() && !href.chars().any(char::is_whitespace) {
                return true;
            }
        }
    }
    if schemes.iter().any(|x| x == "http") {
        if let Some(rest) = href.strip_prefix("http://") {
            let host = rest.split(['/', '?', '#']).next().unwrap_or("");
            if !host.is_empty() && !href.chars().any(char::is_whitespace) {
                return true;
            }
        }
    }
    if schemes.iter().any(|x| x == "mailto") {
        if let Some(rest) = href.strip_prefix("mailto:") {
            if let Some((local, dom)) = rest.split_once('@') {
                let lc = local.chars().count();
                let dc = dom.chars().count();
                if (1..=128).contains(&lc)
                    && (1..=128).contains(&dc)
                    && !local.chars().any(char::is_whitespace)
                    && !dom.chars().any(|c| c.is_whitespace() || c == '@')
                {
                    return true;
                }
            }
        }
    }
    if schemes.iter().any(|x| x == "page") {
        if let Some(pid) = href.strip_prefix("page:") {
            if is_uuid_lower(pid) {
                return true;
            }
        }
    }
    false
}

/// Returns true for `https://`, `http://`, or `mailto:` links (`Doc::isExternal()`).
pub fn is_external(href: &str) -> bool {
    href.starts_with("https://") || href.starts_with("http://") || href.starts_with("mailto:")
}

/// Checks embed hostname shape (`Doc::isEmbedHost()`).
pub fn is_embed_host(host: &str) -> bool {
    if !(4..=253).contains(&host.len()) {
        return false;
    }
    let labels: Vec<&str> = host.split('.').collect();
    if labels.len() < 2 {
        return false;
    }
    for (idx, label) in labels.iter().enumerate() {
        let bytes = label.as_bytes();
        if bytes.is_empty() || bytes.len() > 63 {
            return false;
        }
        let is_last = idx + 1 == labels.len();
        let first_ok = if is_last {
            bytes[0].is_ascii_lowercase()
        } else {
            bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit()
        };
        if !first_ok {
            return false;
        }
        let last_b = bytes[bytes.len() - 1];
        if !(last_b.is_ascii_lowercase() || last_b.is_ascii_digit()) {
            return false;
        }
        if !bytes
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
        {
            return false;
        }
    }
    true
}

/// Extracts and validates the hostname from an `https://` embed URL (`Doc::embedHost()`).
pub fn embed_host(url: &str) -> Option<String> {
    let rest = url.strip_prefix("https://")?;
    let sep_idx = rest.find(['/', '?', '#']);
    let (host, tail) = match sep_idx {
        Some(idx) => (&rest[..idx], Some(&rest[idx..])),
        None => (rest, None),
    };
    if host.is_empty()
        || !host
            .bytes()
            .all(|b| (0x21..=0x7e).contains(&b) && !matches!(b, b'/' | b'?' | b'#'))
    {
        return None;
    }
    if let Some(t) = tail {
        if !t.bytes().all(|b| {
            (0x21..=0x7e).contains(&b)
                && !matches!(
                    b,
                    b'"' | b'\'' | b'<' | b'>' | b'\\' | b'^' | b'`' | b'{' | b'|' | b'}'
                )
        }) {
            return None;
        }
    }
    if is_embed_host(host) {
        Some(host.to_string())
    } else {
        None
    }
}

/// Concatenates rich-text segment `t` fields without formatting (`Doc::plain()`).
pub fn plain_segments(text: &[Value]) -> String {
    let mut out = String::new();
    for seg in text {
        if let Some(t) = seg.get("t").and_then(Value::as_str) {
            out.push_str(t);
        }
    }
    out
}

/// Extracts all derived search, link, child_page, todo, file, att, embed, palette, and mention data (`Doc::extract()`).
pub fn extract(doc: &Value) -> DocExtract {
    let mut out = DocExtract::default();
    let mut ord = 0usize;
    let mut parts = Vec::new();
    if let Some(blocks) = doc.get("blocks").and_then(Value::as_array) {
        collect_extract(blocks, &mut ord, &mut parts, &mut out);
    }
    let plain = parts.join("\n");
    out.plain_text = if plain.chars().count() > PLAIN_TEXT_MAX {
        plain.chars().take(PLAIN_TEXT_MAX).collect()
    } else {
        plain
    };
    out
}

fn collect_extract(
    list: &[Value],
    ord: &mut usize,
    parts: &mut Vec<String>,
    out: &mut DocExtract,
) {
    let excerpt_max = schema().limits.get("excerpt_chars").copied().unwrap_or(200);

    for block_val in list {
        let Some(block) = block_val.as_object() else {
            continue;
        };
        let (Some(btype), Some(id)) = (
            block.get("type").and_then(Value::as_str),
            block.get("id").and_then(Value::as_str),
        ) else {
            continue;
        };

        let mut text = block
            .get("text")
            .and_then(Value::as_array)
            .map(|a| plain_segments(a))
            .unwrap_or_default();

        if btype == "code" {
            if let Some(code_str) = block.get("code").and_then(Value::as_str) {
                text = code_str.to_string();
            }
        }
        if btype == "table" {
            if let Some(rows) = block.get("rows").and_then(Value::as_array) {
                let mut lines = Vec::with_capacity(rows.len());
                for row in rows {
                    let cells = row
                        .get("cells")
                        .and_then(Value::as_array)
                        .map(Vec::as_slice)
                        .unwrap_or(&[]);
                    let mut line = Vec::with_capacity(cells.len());
                    for cell in cells {
                        let cell_txt = cell
                            .get("text")
                            .and_then(Value::as_array)
                            .map(|a| plain_segments(a))
                            .unwrap_or_default();
                        line.push(cell_txt);
                    }
                    lines.push(line.join("\t"));
                }
                text = lines.join("\n");
            }
        }
        if (btype == "image" || btype == "file") && block.get("caption").is_some() {
            if let Some(cap) = block.get("caption").and_then(Value::as_array) {
                text = plain_segments(cap);
            }
        }
        if !text.is_empty() {
            parts.push(text.clone());
        }

        let excerpt: String = if text.chars().count() > excerpt_max {
            text.chars().take(excerpt_max).collect()
        } else {
            text
        };

        out.blocks.push(BlockExcerpt {
            block_id: id.to_string(),
            block_type: btype.to_string(),
            ord: *ord,
            excerpt: excerpt.clone(),
        });
        *ord += 1;

        if btype == "child_page" {
            if let Some(pid) = block.get("page_id").and_then(Value::as_str) {
                if !out.child_pages.iter().any(|x| x == pid) {
                    out.child_pages.push(pid.to_string());
                }
            }
        }
        if btype == "link_to_page" {
            if let Some(pid) = block.get("page_id").and_then(Value::as_str) {
                out.links.push(PageLinkRef {
                    from_block_id: id.to_string(),
                    to_page_id: pid.to_string(),
                });
            }
        }
        if btype == "image" || btype == "file" {
            if let Some(fref) = block.get("file_ref").and_then(Value::as_str) {
                if let Some(fid) = fref.strip_prefix("tbox:") {
                    if !out.files.iter().any(|x| x == fid) {
                        out.files.push(fid.to_string());
                    }
                } else if let Some(aid) = fref.strip_prefix("att:") {
                    if !out.atts.iter().any(|x| x == aid) {
                        out.atts.push(aid.to_string());
                    }
                }
            }
        }
        if btype == "to_do" {
            out.todos.push(TodoItem {
                block_id: id.to_string(),
                checked: block.get("checked").and_then(Value::as_bool) == Some(true),
                text: excerpt,
            });
        }

        let mut rich_lists: Vec<&Vec<Value>> = Vec::new();
        for k in ["text", "caption"] {
            if let Some(arr) = block.get(k).and_then(Value::as_array) {
                rich_lists.push(arr);
            }
        }
        if btype == "table" {
            if let Some(rows) = block.get("rows").and_then(Value::as_array) {
                for row in rows {
                    if let Some(cells) = row.get("cells").and_then(Value::as_array) {
                        for cell in cells {
                            if let Some(arr) = cell.get("text").and_then(Value::as_array) {
                                rich_lists.push(arr);
                            }
                        }
                    }
                }
            }
        }

        for rich in &rich_lists {
            for seg in *rich {
                if let Some(href) = seg
                    .get("m")
                    .and_then(|m| m.get("link"))
                    .and_then(|l| l.get("href"))
                    .and_then(Value::as_str)
                {
                    if let Some(pid) = href.strip_prefix("page:") {
                        out.links.push(PageLinkRef {
                            from_block_id: id.to_string(),
                            to_page_id: pid.to_string(),
                        });
                    }
                }
            }
        }

        let mut color_vals: Vec<&str> = Vec::new();
        if let Some(c) = block.get("color").and_then(Value::as_str) {
            color_vals.push(c);
        }
        if btype == "table" {
            if let Some(rows) = block.get("rows").and_then(Value::as_array) {
                for row in rows {
                    if let Some(c) = row.get("color").and_then(Value::as_str) {
                        color_vals.push(c);
                    }
                    if let Some(cells) = row.get("cells").and_then(Value::as_array) {
                        for cell in cells {
                            if let Some(c) = cell.get("color").and_then(Value::as_str) {
                                color_vals.push(c);
                            }
                        }
                    }
                }
            }
        }
        for rich in &rich_lists {
            for seg in *rich {
                if let Some(c) = seg
                    .get("m")
                    .and_then(|m| m.get("color"))
                    .and_then(Value::as_str)
                {
                    color_vals.push(c);
                }
            }
        }
        for cv in color_vals {
            if let Some(pn) = palette_name(cv) {
                if !out.palette_names.iter().any(|x| x == pn) {
                    out.palette_names.push(pn.to_string());
                }
            }
        }

        'mention_loop: for rich in &rich_lists {
            for seg in *rich {
                if out.mentions.len() >= MENTIONS_MAX {
                    break 'mention_loop;
                }
                let Some(mv) = seg.get("m").and_then(|m| m.get("mention")) else {
                    continue;
                };
                if !mention_shape_ok(mv) {
                    continue;
                }
                let kind = mv.get("kind").and_then(Value::as_str).unwrap_or("");
                let id_val = mv.get("id");
                let mid = if kind == "user" {
                    MentionId::User(id_val.and_then(Value::as_i64).unwrap_or(0))
                } else {
                    MentionId::Text(id_val.and_then(Value::as_str).unwrap_or("").to_string())
                };
                let pair = MentionRef {
                    kind: kind.to_string(),
                    id: mid,
                };
                if !out.mentions.contains(&pair) {
                    out.mentions.push(pair);
                }
            }
        }

        if btype == "embed" {
            if let Some(u) = block.get("url").and_then(Value::as_str) {
                out.embeds.push(u.to_string());
            }
        }

        if let Some(children) = block.get("children").and_then(Value::as_array) {
            collect_extract(children, ord, parts, out);
        }
    }
}

pub fn plain_text(doc: &Value) -> String {
    extract(doc).plain_text
}

pub fn block_excerpts(doc: &Value) -> Vec<BlockExcerpt> {
    extract(doc).blocks
}

pub fn extract_mentions(doc: &Value) -> Vec<MentionRef> {
    extract(doc).mentions
}

pub fn extract_page_links(doc: &Value) -> Vec<PageLinkRef> {
    extract(doc).links
}

pub fn extract_embed_hosts(doc: &Value) -> Vec<String> {
    let mut hosts = Vec::new();
    for url in extract(doc).embeds {
        if let Some(h) = embed_host(&url) {
            if !hosts.contains(&h) {
                hosts.push(h);
            }
        }
    }
    hosts
}

pub fn checklist_summary(doc: &Value) -> ChecklistSummary {
    let items = extract(doc).todos;
    let total = items.len();
    let checked = items.iter().filter(|t| t.checked).count();
    ChecklistSummary {
        total,
        checked,
        unchecked: total - checked,
        items,
    }
}

/// Builds Hangul bigram search index string matching `community_search_text()` (`routes.php`).
pub fn extract_search_text(title: &str, doc: &Value, tags: &[&str]) -> String {
    let plain = plain_text(doc);
    let mut parts: Vec<&str> = Vec::with_capacity(2 + tags.len());
    parts.push(title);
    parts.extend_from_slice(tags);
    parts.push(&plain);
    index_text(&parts).0
}

/// Normalizes/sanitizes a block document into canonical `{ "schema": 1, "blocks": [...] }` shape.
/// Preserves valid block/segment fields, strips invalid control chars/disallowed marks, ensures UUIDv4 IDs.
pub fn sanitize_doc(doc: &Value) -> Value {
    let blocks = doc
        .get("blocks")
        .and_then(Value::as_array)
        .map(|arr| sanitize_blocks(arr))
        .unwrap_or_default();
    json!({
        "schema": schema().schema,
        "blocks": blocks,
    })
}

fn sanitize_blocks(list: &[Value]) -> Vec<Value> {
    let s = schema();
    let allowed_colors = color_values();
    let mut out = Vec::with_capacity(list.len());

    for item in list {
        let Some(obj) = item.as_object() else {
            continue;
        };
        let Some(btype) = obj.get("type").and_then(Value::as_str) else {
            continue;
        };
        if !s.blocks.contains_key(btype) {
            continue;
        }
        let mut clean = Map::new();
        let id = obj
            .get("id")
            .and_then(Value::as_str)
            .filter(|id| is_uuid_v4_lower(id))
            .map(str::to_string)
            .unwrap_or_else(uuid4);
        clean.insert("id".to_string(), Value::String(id));
        clean.insert("type".to_string(), Value::String(btype.to_string()));

        if let Some(col) = obj.get("color").and_then(Value::as_str) {
            if color_ok(col, &allowed_colors) {
                clean.insert("color".to_string(), Value::String(col.to_string()));
            }
        }
        if let Some(al) = obj.get("align").and_then(Value::as_str) {
            if s.block_common.align.iter().any(|x| x == al) {
                clean.insert("align".to_string(), Value::String(al.to_string()));
            }
        }
        if let Some(sz) = obj.get("size").and_then(Value::as_str) {
            if s.block_common.size.iter().any(|x| x == sz) {
                clean.insert("size".to_string(), Value::String(sz.to_string()));
            }
        }

        if let Some(spec) = s.blocks.get(btype).and_then(Value::as_object) {
            for (field, _) in spec {
                if field == "children" {
                    if let Some(ch) = obj.get("children").and_then(Value::as_array) {
                        clean.insert("children".to_string(), Value::Array(sanitize_blocks(ch)));
                    }
                    continue;
                }
                let Some(v) = obj.get(field) else {
                    continue;
                };
                if field == "text" || field == "caption" {
                    if let Some(arr) = v.as_array() {
                        clean.insert(field.clone(), Value::Array(sanitize_richtext(arr, &allowed_colors)));
                    }
                } else {
                    clean.insert(field.clone(), v.clone());
                }
            }
        }
        out.push(Value::Object(clean));
    }
    out
}

fn sanitize_richtext(segments: &[Value], allowed_colors: &[String]) -> Vec<Value> {
    let mut out = Vec::with_capacity(segments.len());
    for seg in segments {
        let Some(obj) = seg.as_object() else {
            continue;
        };
        let Some(t) = obj.get("t").and_then(Value::as_str) else {
            continue;
        };
        let clean_t: String = t
            .chars()
            .filter(|&c| c == '\n' || !c.is_control())
            .collect();
        let mut clean_marks = Map::new();
        if let Some(marks) = obj.get("m").and_then(Value::as_object) {
            for (k, v) in marks {
                match k.as_str() {
                    "bold" | "italic" | "underline" | "strike" | "code" => {
                        if v.as_bool() == Some(true) {
                            clean_marks.insert(k.clone(), Value::Bool(true));
                        }
                    }
                    "color" => {
                        if let Some(cs) = v.as_str() {
                            if color_ok(cs, allowed_colors) {
                                clean_marks.insert(k.clone(), Value::String(cs.to_string()));
                            }
                        }
                    }
                    "link" => {
                        if let Some(href) = v.get("href").and_then(Value::as_str) {
                            if scheme_ok(href) {
                                clean_marks.insert(k.clone(), json!({ "href": href }));
                            }
                        }
                    }
                    "mention" => {
                        if mention_shape_ok(v) && clean_t == "@" && !marks.contains_key("link") {
                            clean_marks.insert(k.clone(), v.clone());
                        }
                    }
                    _ => {}
                }
            }
        }
        out.push(json!({ "t": clean_t, "m": Value::Object(clean_marks) }));
    }
    out
}

/// Computes block-level diff and summary between two document versions.
pub fn compute_diff(old_doc: &Value, new_doc: &Value) -> DocDiff {
    let old_blocks = block_excerpts(old_doc);
    let new_blocks = block_excerpts(new_doc);

    let old_map: HashMap<&str, &BlockExcerpt> = old_blocks
        .iter()
        .map(|b| (b.block_id.as_str(), b))
        .collect();
    let new_map: HashMap<&str, &BlockExcerpt> = new_blocks
        .iter()
        .map(|b| (b.block_id.as_str(), b))
        .collect();

    let mut added = Vec::new();
    let mut removed = Vec::new();
    let mut modified = Vec::new();
    let mut unchanged_count = 0usize;

    for nb in &new_blocks {
        match old_map.get(nb.block_id.as_str()) {
            None => added.push(BlockDiffEntry {
                block_id: nb.block_id.clone(),
                block_type: nb.block_type.clone(),
                excerpt: nb.excerpt.clone(),
            }),
            Some(ob) => {
                if ob.block_type != nb.block_type || ob.excerpt != nb.excerpt {
                    modified.push(BlockDiffEntry {
                        block_id: nb.block_id.clone(),
                        block_type: nb.block_type.clone(),
                        excerpt: nb.excerpt.clone(),
                    });
                } else {
                    unchanged_count += 1;
                }
            }
        }
    }

    for ob in &old_blocks {
        if !new_map.contains_key(ob.block_id.as_str()) {
            removed.push(BlockDiffEntry {
                block_id: ob.block_id.clone(),
                block_type: ob.block_type.clone(),
                excerpt: ob.excerpt.clone(),
            });
        }
    }

    let summary = format!(
        "추가 {} · 수정 {} · 삭제 {}",
        added.len(),
        modified.len(),
        removed.len()
    );

    DocDiff {
        added,
        removed,
        modified,
        unchanged_count,
        summary,
    }
}

pub fn uuid4() -> String {
    Uuid::new_v4().to_string()
}

pub fn empty_doc() -> Value {
    json!({
        "schema": 1,
        "blocks": [{ "id": uuid4(), "type": "paragraph", "text": [{ "t": "", "m": {} }] }]
    })
}

fn seg_text_plain(s: &str) -> Value {
    json!([{ "t": s, "m": {} }])
}

fn mk_block(btype: &str, mut fields: Map<String, Value>) -> Value {
    fields.insert("id".to_string(), Value::String(uuid4()));
    fields.insert("type".to_string(), Value::String(btype.to_string()));
    Value::Object(fields)
}

fn mk_heading(level: i64, text: &str) -> Value {
    let mut m = Map::new();
    m.insert("level".to_string(), json!(level));
    m.insert("text".to_string(), seg_text_plain(text));
    mk_block("heading", m)
}

fn mk_para(text: &str) -> Value {
    let mut m = Map::new();
    m.insert("text".to_string(), seg_text_plain(text));
    mk_block("paragraph", m)
}

fn mk_bullet(text: &str) -> Value {
    let mut m = Map::new();
    m.insert("text".to_string(), seg_text_plain(text));
    mk_block("bulleted", m)
}

fn mk_todo(text: &str, checked: bool) -> Value {
    let mut m = Map::new();
    m.insert("checked".to_string(), json!(checked));
    m.insert("text".to_string(), seg_text_plain(text));
    mk_block("to_do", m)
}

fn mk_callout(icon: &str, text: &str) -> Value {
    let mut m = Map::new();
    m.insert("icon".to_string(), json!(icon));
    m.insert("text".to_string(), seg_text_plain(text));
    mk_block("callout", m)
}

/// Default personal workspace "시작하기" document (`Doc::welcomeDoc()`).
pub fn welcome_doc() -> Value {
    json!({
        "schema": 1,
        "blocks": [
            mk_heading(1, "시작하기"),
            mk_para("여기는 내 개인 업무 공간입니다. 「편집」을 누르고 쓰면 자동으로 저장됩니다."),
            mk_heading(2, "쓰는 방법"),
            mk_bullet("편집하는 동안 본문 위에 도구줄이 붙어 있습니다. 맨 앞 「블록 추가」를 누르면 제목·목록·할 일·인용·강조 상자·구분선·코드·토글·표·단 나누기·하위 페이지를 골라 넣을 수 있습니다."),
            mk_bullet("줄 맨 앞에서 # 과 빈칸을 치면 큰 제목이, - 와 빈칸을 치면 글머리 목록이, [] 와 빈칸을 치면 할 일이 됩니다."),
            mk_bullet("글자를 골라 도구줄의 「색」·「배경」으로 칠하고, 「링크」로 주소를 겁니다."),
            mk_bullet("되돌리기는 Ctrl+Z, 다시 하기는 Ctrl+Shift+Z 입니다."),
            mk_heading(2, "파일 붙이기"),
            mk_bullet("파일은 먼저 자료실에 올립니다. 「블록 추가」의 「파일」·「그림」으로 자료실에 올린 파일을 페이지에 붙입니다 — 받는 사람은 자료실에서 자기 권한으로 받습니다."),
            mk_heading(2, "찾기와 알림"),
            mk_bullet("왼쪽 「검색」을 누르거나 Ctrl+K 를 누르면 내가 볼 수 있는 페이지를 찾습니다."),
            mk_bullet("누가 댓글에서 나를 부르거나 내 댓글에 답글을 달면 왼쪽 「알림」 종에 수가 뜹니다."),
            mk_heading(2, "함께 쓰기"),
            mk_bullet("제목 아래 「공개 범위」의 「바꾸기」로 팀·사내에 열거나, 같은 창에서 사람을 골라 보여 줄 수 있습니다."),
            mk_bullet("다 쓴 글은 「게시」로 게시판에 올려 함께 봅니다. 왼쪽 「게시판」에서 다른 사람의 글도 읽습니다."),
            mk_heading(2, "오늘 할 일"),
            mk_todo("이 줄을 눌러 체크해 보기", false),
            mk_todo("새 페이지를 하나 만들어 보기", false),
            mk_todo("Ctrl+K 로 이 페이지를 찾아보기", false),
            mk_callout("💡", "이 공간의 페이지는 처음에 나와 관리자만 볼 수 있습니다(비공개). 넓히려면 「공개 범위」를 바꾸세요."),
        ]
    })
}

/// Guest read-only "시작하기" document (`Doc::welcomeDocReadOnly()`).
pub fn welcome_doc_read_only() -> Value {
    json!({
        "schema": 1,
        "blocks": [
            mk_heading(1, "시작하기"),
            mk_para("이 계정은 손님 계정이라 커뮤니티에서 읽기만 할 수 있습니다. 페이지를 만들거나 고치거나 댓글을 쓸 수는 없습니다."),
            mk_heading(2, "볼 수 있는 곳"),
            mk_bullet("왼쪽 「게시판」에서 볼 수 있는 게시판의 글을 읽습니다."),
            mk_bullet("다른 사람이 나에게 보여 준 페이지는 왼쪽 「공유받은 페이지」에 나옵니다."),
            mk_heading(2, "찾기와 알림"),
            mk_bullet("왼쪽 「검색」을 누르거나 Ctrl+K 를 누르면 내가 볼 수 있는 페이지를 찾습니다."),
            mk_bullet("새로 알릴 일이 있으면 왼쪽 「알림」 종에 수가 뜹니다."),
            mk_callout("💡", "더 많은 기능이 필요하면 관리자에게 계정 역할을 물어보세요."),
        ]
    })
}

/// Strips attachments, child pages, buttons, db views, mentions, and unchecks todos (`Doc::templateBody()`).
pub fn template_body(doc: &Value) -> (Value, usize) {
    let mut dropped = 0usize;
    let raw_blocks = doc
        .get("blocks")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let mut blocks = strip_for_template(raw_blocks, &mut dropped);
    if blocks.is_empty() {
        blocks.push(json!({
            "id": uuid4(),
            "type": "paragraph",
            "text": []
        }));
    }
    (json!({ "schema": 1, "blocks": blocks }), dropped)
}

fn strip_for_template(list: &[Value], dropped: &mut usize) -> Vec<Value> {
    let mut out = Vec::new();
    for item in list {
        let Some(mut block) = item.as_object().cloned() else {
            continue;
        };
        let btype = block
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        if TEMPLATE_DROP.contains(&btype.as_str()) {
            *dropped += 1 + count_blocks_value(block.get("children"));
            continue;
        }
        if btype == "synced_source" {
            if let Some(ch) = block.get("children").and_then(Value::as_array) {
                out.extend(strip_for_template(ch, dropped));
            }
            continue;
        }
        if btype == "to_do" {
            block.insert("checked".to_string(), Value::Bool(false));
        }
        for rk in ["text", "caption"] {
            let next = block.get(rk).and_then(Value::as_array).map(|arr| drop_mentions(arr));
            if let Some(arr) = next {
                block.insert(rk.to_string(), Value::Array(arr));
            }
        }
        if btype == "table" {
            if let Some(rows) = block.get_mut("rows").and_then(Value::as_array_mut) {
                for row in rows {
                    if let Some(cells) = row.get_mut("cells").and_then(Value::as_array_mut) {
                        for cell in cells {
                            if let Some(cell_obj) = cell.as_object_mut() {
                                if let Some(arr) =
                                    cell_obj.get("text").and_then(Value::as_array)
                                {
                                    cell_obj.insert(
                                        "text".to_string(),
                                        Value::Array(drop_mentions(arr)),
                                    );
                                }
                            }
                        }
                    }
                }
            }
        }
        if let Some(ch) = block.get("children").and_then(Value::as_array) {
            block.insert("children".to_string(), Value::Array(strip_for_template(ch, dropped)));
        }
        out.push(Value::Object(block));
    }
    out
}

fn drop_mentions(rich: &[Value]) -> Vec<Value> {
    rich.iter()
        .map(|seg| {
            let Some(mut obj) = seg.as_object().cloned() else {
                return seg.clone();
            };
            if let Some(m_obj) = obj.get_mut("m").and_then(Value::as_object_mut) {
                m_obj.remove("mention");
            }
            Value::Object(obj)
        })
        .collect()
}

/// Assigns fresh UUIDv4 IDs to every block in the document (`Doc::freshIds()`).
pub fn fresh_ids(doc: &Value) -> Value {
    let mut out = doc.as_object().cloned().unwrap_or_default();
    let blocks = doc
        .get("blocks")
        .and_then(Value::as_array)
        .map(|arr| walk_fresh_ids(arr))
        .unwrap_or_default();
    out.insert("blocks".to_string(), Value::Array(blocks));
    Value::Object(out)
}

fn walk_fresh_ids(list: &[Value]) -> Vec<Value> {
    list.iter()
        .map(|item| {
            let Some(mut obj) = item.as_object().cloned() else {
                return item.clone();
            };
            obj.insert("id".to_string(), Value::String(uuid4()));
            if let Some(ch) = obj.get("children").and_then(Value::as_array) {
                obj.insert("children".to_string(), Value::Array(walk_fresh_ids(ch)));
            }
            Value::Object(obj)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn welcome_docs_pass_stage_10_validation() {
        let w = welcome_doc();
        let res = validate_doc(&w, 10);
        assert!(res.ok, "welcome_doc errors: {:?}", res.errors);

        let ro = welcome_doc_read_only();
        let res_ro = validate_doc(&ro, 10);
        assert!(res_ro.ok, "welcome_doc_read_only errors: {:?}", res_ro.errors);
    }

    #[test]
    fn rejects_unknown_keys_bad_schemes_and_stage_violations() {
        let bad = json!({
            "schema": 1,
            "blocks": [{
                "id": uuid4(),
                "type": "paragraph",
                "text": [{
                    "t": "click",
                    "m": { "link": { "href": "javascript:alert(1)" } }
                }],
                "extra": 1
            }]
        });
        let res = validate_doc(&bad, 3);
        assert!(!res.ok);
        assert!(res.errors.iter().any(|e| e.reason == "unknown_key"));
        assert!(res.errors.iter().any(|e| e.reason == "bad_scheme"));

        let embed_stage3 = json!({
            "schema": 1,
            "blocks": [{
                "id": uuid4(),
                "type": "embed",
                "url": "https://www.youtube.com/watch?v=dQw4w9WgXcQ"
            }]
        });
        let r3 = validate_doc(&embed_stage3, 3);
        assert!(!r3.ok);
        assert_eq!(r3.errors[0].reason, "type_not_in_stage");

        let r7 = validate_doc(&embed_stage3, 7);
        assert!(r7.ok, "stage 7 embed failed: {:?}", r7.errors);
    }

    #[test]
    fn validates_palette_names_mentions_and_embed_hosts() {
        assert!(is_palette_name("brand-1"));
        assert!(!is_palette_name("x-bg"));
        assert_eq!(palette_name("pal:brand-1_bg"), Some("brand-1"));
        assert_eq!(palette_name("pal:x-bg"), None);

        assert!(is_embed_host("www.youtube.com"));
        assert!(!is_embed_host("127.0.0.1"));
        assert!(!is_embed_host("localhost"));
        assert_eq!(
            embed_host("https://www.youtube.com/embed/abc?rel=0"),
            Some("www.youtube.com".to_string())
        );
        assert_eq!(embed_host("https://user@youtube.com/"), None);
        assert_eq!(embed_host("https://youtube.com/a\"b"), None);

        assert!(is_mention_date("2026-02-28"));
        assert!(!is_mention_date("2026-02-29"));
        assert!(is_mention_user_id(42));
        assert!(!is_mention_user_id(0));
    }

    #[test]
    fn extract_template_body_checklist_and_diff_work() {
        let id1 = uuid4();
        let id2 = uuid4();
        let fid = uuid4();
        let pid = uuid4();
        let doc1 = json!({
            "schema": 1,
            "blocks": [
                {
                    "id": id1,
                    "type": "to_do",
                    "checked": true,
                    "text": [
                        { "t": "@", "m": { "mention": { "kind": "user", "id": 7 } } },
                        { "t": " 회의 준비", "m": {} }
                    ]
                },
                {
                    "id": id2,
                    "type": "image",
                    "file_ref": format!("att:{fid}"),
                    "width": "normal",
                    "caption": [{ "t": "도표", "m": { "link": { "href": format!("page:{pid}") } } }]
                }
            ]
        });

        let ex = extract(&doc1);
        assert_eq!(ex.atts, vec![fid]);
        assert_eq!(ex.links.len(), 1);
        assert_eq!(ex.mentions.len(), 1);
        assert_eq!(checklist_summary(&doc1).checked, 1);

        let (tpl, dropped) = template_body(&doc1);
        assert_eq!(dropped, 1);
        assert_eq!(tpl["blocks"][0]["checked"], false);
        assert!(tpl["blocks"][0]["text"][0]["m"].get("mention").is_none());

        let doc2 = json!({
            "schema": 1,
            "blocks": [
                {
                    "id": id1,
                    "type": "to_do",
                    "checked": false,
                    "text": [{ "t": "바뀐 할 일", "m": {} }]
                },
                {
                    "id": uuid4(),
                    "type": "paragraph",
                    "text": [{ "t": "새 문단", "m": {} }]
                }
            ]
        });
        let diff = compute_diff(&doc1, &doc2);
        assert_eq!(diff.added.len(), 1);
        assert_eq!(diff.modified.len(), 1);
        assert_eq!(diff.removed.len(), 1);
        assert_eq!(diff.summary, "추가 1 · 수정 1 · 삭제 1");
    }

    #[test]
    fn sanitize_doc_strips_invalid_controls_and_bad_links() {
        let dirty = json!({
            "schema": 99,
            "blocks": [{
                "id": "not-a-uuid",
                "type": "paragraph",
                "text": [{ "t": "hi\x00there", "m": { "link": { "href": "javascript:x" }, "bold": true } }]
            }]
        });
        let clean = sanitize_doc(&dirty);
        assert_eq!(clean["schema"], 1);
        assert_eq!(clean["blocks"][0]["text"][0]["t"], "hithere");
        assert!(clean["blocks"][0]["text"][0]["m"].get("link").is_none());
        assert_eq!(clean["blocks"][0]["text"][0]["m"]["bold"], true);
        assert!(validate_doc(&clean, 10).ok);
    }
}

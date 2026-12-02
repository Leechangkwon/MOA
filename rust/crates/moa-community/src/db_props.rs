use std::collections::{HashMap, HashSet};

use axum::http::StatusCode;
use chrono::{Duration, NaiveDate, NaiveDateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use sqlx::{Executor, FromRow, PgPool, Postgres, QueryBuilder, Transaction};
use uuid::Uuid;

use moa_core::authz::{can_community_write, can_read_item, PermissionSpec};
use moa_db::models::UserRow;

use crate::authz::{
    self, can_see_form_identity, decide_mention_target, decide_page_read, decide_web_publish,
    AuthUser, PageRow as AuthPageRow,
};
use crate::doc;
use crate::shared_sql::{
    community_authz, community_next_position, community_page_row_by_id,
    community_page_row_nodoc, community_rewrite_derived, community_visible_pages_where,
    effective_share_viewer_id, load_user_permissions, push_share_rank_join, PageRow, SpaceRow,
};

// ─── Constants (DbProps.php & DbViews.php) ───────────────────────────────────

pub const TYPES: &[&str] = &[
    "text",
    "number",
    "checkbox",
    "url",
    "email",
    "phone",
    "date",
    "select",
    "multi_select",
    "person",
    "relation",
    "file",
];

pub const FORM_TYPES: &[&str] = &[
    "text",
    "number",
    "checkbox",
    "url",
    "email",
    "phone",
    "date",
    "select",
    "multi_select",
];

pub const PUBLIC_FORM_TYPES: &[&str] = &[
    "text",
    "number",
    "checkbox",
    "date",
    "select",
    "multi_select",
];

pub const BUILTINS: &[&str] = &[
    "title", "status", "owner", "created", "updated", "due", "verified", "assignee",
];

pub const RESERVED_NAMES: &[&str] = &[
    "제목",
    "상태",
    "소유자",
    "만든 때",
    "고친 때",
    "기한",
    "검증",
];

pub const COMMUNITY_STATUSES: &[&str] = &["todo", "doing", "review", "done", "hold"];

pub const MAX_PROPS: usize = 30;
pub const MAX_OPTIONS: usize = 50;
pub const MAX_MULTI: usize = 20;
pub const TEXT_MAX: usize = 2000;
pub const NAME_MAX: usize = 50;
pub const MAX_ROWS: i64 = 5000;
pub const MAX_FILTERS: usize = 10;
pub const MAX_SORTS: usize = 3;
pub const MAX_RELATION: usize = 20;
pub const MAX_FILES: usize = 10;
pub const MAX_VIEWS: usize = 20;
pub const MAX_VIEW_JSON_BYTES: usize = 16384;

pub const VIEW_TYPES: &[&str] = &[
    "table", "overview", "list", "board", "timeline", "gantt", "calendar", "dashboard", "chart",
    "messages", "knowledge", "form", "rules",
];

pub const BASE_VIEW_FIELDS: &[&str] = &[
    "name",
    "type",
    "filter",
    "sort",
    "hidden",
    "is_default",
    "visible_cols",
    "sub_group_by",
    "collapsed_subtasks",
];

pub const SECTION_KEY: &str = "section";
pub const PROJECT_COLORS: &[&str] = &["peach", "lilac", "mint", "sand"];

pub const FORM_HOURLY_PER_USER_LIMIT: i64 = 30;
pub const FORM_DAILY_LIMIT: i64 = 1000;

// ─── Core Schema / View Types ────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PropDef {
    pub key: String,
    pub name: String,
    #[serde(rename = "type")]
    pub prop_type: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub options: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub option_labels: Option<HashMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub depends: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilterPart {
    pub frag: &'static str,
    pub key_bind: Option<String>,
    pub val_bind: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SortPart {
    pub frag: &'static str,
    pub key_bind: Option<String>,
    pub desc: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SummaryMeta {
    pub key: String,
    pub alias: String,
    pub kinds: Vec<&'static str>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompiledSummary {
    pub select_sql: String,
    pub binds: Vec<String>,
    pub needs_today: bool,
    pub meta: Vec<SummaryMeta>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DateRangeSql {
    pub sql: &'static str,
    pub key_bind: Option<String>,
    pub from: String,
    pub to: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectPresetResult {
    pub schema: Vec<PropDef>,
    pub views: Vec<Value>,
    pub added_prop: bool,
    pub added_views: Vec<String>,
}

#[derive(Debug, Clone, FromRow)]
pub struct DbRow {
    pub id: i64,
    pub public_id: Uuid,
    pub page_id: i64,
    pub schema: Value,
    pub views: Value,
    pub updated_at: chrono::DateTime<Utc>,
    pub purpose: Option<String>,
    pub color: Option<String>,
    pub page_public_id: Uuid,
}

#[derive(Debug, Clone, Serialize)]
pub struct LinkTitleOut {
    pub title: String,
    pub icon: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct FileTitleOut {
    pub name: String,
    pub size: i64,
    pub image: bool,
}

#[derive(Debug)]
pub enum ChartDataError {
    InvalidArg(&'static str),
    Db(sqlx::Error),
}

#[derive(Debug)]
pub enum FormSubmitError {
    RateLimit,
    TooManyRows,
    Db(sqlx::Error),
}

impl From<sqlx::Error> for FormSubmitError {
    fn from(err: sqlx::Error) -> Self {
        Self::Db(err)
    }
}

// ─── Pure Helpers (DbProps & DbViews) ────────────────────────────────────────

pub fn project_section_prop() -> PropDef {
    PropDef {
        key: SECTION_KEY.to_string(),
        name: "섹션".to_string(),
        prop_type: "select".to_string(),
        options: Some(vec![
            "00. 준비".to_string(),
            "01. 진행".to_string(),
            "02. 마무리".to_string(),
        ]),
        option_labels: None,
        target: None,
        depends: None,
    }
}

pub fn project_views_raw() -> Vec<Value> {
    vec![
        json!({ "name": "목록", "type": "list", "group_by": "section" }),
        json!({ "name": "보드", "type": "board", "group_by": "section" }),
        json!({ "name": "타임라인", "type": "timeline", "date_prop": "due" }),
        json!({ "name": "달력", "type": "calendar", "date_prop": "due" }),
    ]
}

pub fn new_key() -> String {
    format!("p{}", hex::encode(rand::random::<[u8; 4]>()))
}

pub fn new_view_id() -> String {
    format!("v{}", hex::encode(rand::random::<[u8; 4]>()))
}

pub fn is_view_id(s: &str) -> bool {
    let bytes = s.as_bytes();
    bytes.len() == 9
        && bytes[0] == b'v'
        && bytes[1..]
            .iter()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

pub fn is_prop_key(key: &str) -> bool {
    if key == SECTION_KEY {
        return true;
    }
    let bytes = key.as_bytes();
    bytes.len() == 9
        && bytes[0] == b'p'
        && bytes[1..]
            .iter()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

pub fn is_uuid_lower(s: &str) -> bool {
    doc::is_uuid_lower(s)
}

fn is_unicode_c(ch: char) -> bool {
    ch.is_control()
        || matches!(
            ch,
            '\u{00AD}'
                | '\u{061C}'
                | '\u{180E}'
                | '\u{200B}'..='\u{200F}'
                | '\u{2028}'..='\u{202F}'
                | '\u{2060}'..='\u{206F}'
                | '\u{FEFF}'
                | '\u{FFF9}'..='\u{FFFB}'
        )
}

pub fn is_valid_username_token(s: &str) -> bool {
    let b = s.as_bytes();
    !b.is_empty()
        && b.len() <= 64
        && b.iter()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'.' | b'-'))
}

pub fn is_valid_lower_username_token(s: &str) -> bool {
    let b = s.as_bytes();
    (3..=64).contains(&b.len())
        && b.iter()
            .all(|c| matches!(c, b'a'..=b'z' | b'0'..=b'9' | b'_' | b'.' | b'-'))
}

fn ascii_lower(s: &str) -> String {
    s.to_ascii_lowercase()
}

pub fn find_prop<'a>(schema: &'a [PropDef], key: &str) -> Option<&'a PropDef> {
    schema.iter().find(|p| p.key == key)
}

pub fn clean_name(raw: &Value) -> Option<String> {
    let s = raw.as_str()?;
    let trimmed = s.trim();
    if trimmed.is_empty()
        || trimmed.chars().count() > NAME_MAX
        || trimmed.chars().any(is_unicode_c)
    {
        return None;
    }
    Some(trimmed.to_string())
}

pub fn name_free(schema: &[PropDef], name: &str, except_key: Option<&str>) -> bool {
    let low = ascii_lower(name);
    if RESERVED_NAMES.iter().any(|r| ascii_lower(r) == low) {
        return false;
    }
    for p in schema {
        if except_key.is_some_and(|ek| ek == p.key) {
            continue;
        }
        if ascii_lower(&p.name) == low {
            return false;
        }
    }
    true
}

pub fn clean_options(raw: &Value, allow_empty: bool) -> Option<Vec<String>> {
    let arr = raw.as_array()?;
    if (!allow_empty && arr.is_empty()) || arr.len() > MAX_OPTIONS {
        return None;
    }
    let mut out = Vec::with_capacity(arr.len());
    let mut seen = HashSet::with_capacity(arr.len());
    for item in arr {
        let name = clean_name(item)?;
        let low = ascii_lower(&name);
        if !seen.insert(low) {
            return None;
        }
        out.push(name);
    }
    Some(out)
}

pub fn clean_day(raw: &str) -> Option<String> {
    let bytes = raw.as_bytes();
    if bytes.len() != 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return None;
    }
    if !bytes
        .iter()
        .enumerate()
        .all(|(i, b)| i == 4 || i == 7 || b.is_ascii_digit())
    {
        return None;
    }
    NaiveDate::parse_from_str(raw, "%Y-%m-%d").ok()?;
    Some(raw.to_string())
}

pub fn clean_date(raw: &Value) -> Option<String> {
    let s = raw.as_str()?;
    if s.len() == 10 {
        return clean_day(s);
    }
    if s.len() == 16 && s.as_bytes()[10] == b'T' && s.as_bytes()[13] == b':' {
        clean_day(&s[..10])?;
        let hh: u32 = s[11..13].parse().ok()?;
        let mm: u32 = s[14..16].parse().ok()?;
        if hh <= 23 && mm <= 59 && s[11..13].bytes().all(|b| b.is_ascii_digit()) && s[14..16].bytes().all(|b| b.is_ascii_digit()) {
            return Some(s.to_string());
        }
    }
    None
}

fn is_valid_http_url(s: &str) -> bool {
    if s.len() > 2000 || s.bytes().any(|b| b <= 0x1f || b == 0x7f) {
        return false;
    }
    let lower = s.to_ascii_lowercase();
    let rest = if let Some(r) = lower.strip_prefix("https://") {
        r
    } else if let Some(r) = lower.strip_prefix("http://") {
        r
    } else {
        return false;
    };
    if rest.is_empty() || s.chars().any(char::is_whitespace) {
        return false;
    }
    let first = rest.as_bytes()[0];
    !matches!(first, b'/' | b'?' | b'#')
}

fn is_valid_email(s: &str) -> bool {
    if s.is_empty() || s.len() > 254 || s.chars().any(|c| c.is_whitespace() || is_unicode_c(c)) {
        return false;
    }
    let Some((local, domain)) = s.split_once('@') else {
        return false;
    };
    if local.is_empty() || local.len() > 64 || domain.is_empty() || domain.contains('@') {
        return false;
    }
    if local.starts_with('.') || local.ends_with('.') || local.contains("..") {
        return false;
    }
    if !local.bytes().all(|b| {
        b.is_ascii_alphanumeric()
            || matches!(
                b,
                b'!' | b'#' | b'$' | b'%' | b'&' | b'\'' | b'*' | b'+' | b'-' | b'/' | b'=' | b'?' | b'^' | b'_' | b'`' | b'{' | b'|' | b'}' | b'~' | b'.'
            )
    }) {
        return false;
    }
    let labels: Vec<&str> = domain.split('.').collect();
    if labels.len() < 2 {
        return false;
    }
    for (idx, lbl) in labels.iter().enumerate() {
        let bytes = lbl.as_bytes();
        if bytes.is_empty() || bytes.len() > 63 {
            return false;
        }
        if !bytes[0].is_ascii_alphanumeric() || !bytes[bytes.len() - 1].is_ascii_alphanumeric() {
            return false;
        }
        if !bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || *b == b'-')
        {
            return false;
        }
        if idx + 1 == labels.len() && bytes.len() < 2 {
            return false;
        }
    }
    true
}

fn is_valid_phone(s: &str) -> bool {
    let bytes = s.as_bytes();
    if bytes.is_empty() || bytes.len() > 30 {
        return false;
    }
    let mut has_digit = false;
    for &b in bytes {
        if b.is_ascii_digit() {
            has_digit = true;
        } else if !matches!(b, b'+' | b'-' | b'(' | b')' | b' ' | b'.') {
            return false;
        }
    }
    has_digit
}

pub fn clean_value(prop: &PropDef, value: &Value) -> Result<Option<Value>, ()> {
    if value.is_null() {
        return Ok(None);
    }
    match prop.prop_type.as_str() {
        "text" => {
            let s = value.as_str().ok_or(())?;
            if s.chars().count() > TEXT_MAX || s.chars().any(|c| c != '\n' && is_unicode_c(c)) {
                return Err(());
            }
            if s.trim().is_empty() {
                Ok(None)
            } else {
                Ok(Some(Value::String(s.to_string())))
            }
        }
        "number" => {
            let n = value.as_number().ok_or(())?;
            let f = n.as_f64().ok_or(())?;
            if !f.is_finite() || f.abs() > 1e15 {
                return Err(());
            }
            Ok(Some(Value::Number(n.clone())))
        }
        "checkbox" => {
            let b = value.as_bool().ok_or(())?;
            Ok(Some(Value::Bool(b)))
        }
        "url" => {
            let s = value.as_str().ok_or(())?;
            if !is_valid_http_url(s) {
                return Err(());
            }
            Ok(Some(Value::String(s.to_string())))
        }
        "email" => {
            let s = value.as_str().ok_or(())?;
            if !is_valid_email(s) {
                return Err(());
            }
            Ok(Some(Value::String(s.to_string())))
        }
        "phone" => {
            let s = value.as_str().ok_or(())?;
            if !is_valid_phone(s) {
                return Err(());
            }
            Ok(Some(Value::String(s.to_string())))
        }
        "date" => {
            let obj = value.as_object().ok_or(())?;
            if obj.keys().any(|k| k != "start" && k != "end") {
                return Err(());
            }
            let start_raw = obj.get("start").ok_or(())?;
            let start = clean_date(start_raw).ok_or(())?;
            let end = match obj.get("end") {
                None | Some(Value::Null) => None,
                Some(ev) => {
                    let e = clean_date(ev).ok_or(())?;
                    if e < start {
                        return Err(());
                    }
                    Some(e)
                }
            };
            match end {
                None => Ok(Some(json!({ "start": start }))),
                Some(e) => Ok(Some(json!({ "start": start, "end": e }))),
            }
        }
        "select" => {
            let s = value.as_str().ok_or(())?;
            let opts = prop.options.as_deref().unwrap_or(&[]);
            if !opts.iter().any(|o| o == s) {
                return Err(());
            }
            Ok(Some(Value::String(s.to_string())))
        }
        "multi_select" => {
            let arr = value.as_array().ok_or(())?;
            if arr.len() > MAX_MULTI {
                return Err(());
            }
            let opts = prop.options.as_deref().unwrap_or(&[]);
            let mut out = Vec::with_capacity(arr.len());
            for item in arr {
                let s = item.as_str().ok_or(())?;
                if !opts.iter().any(|o| o == s) || out.iter().any(|prev| prev == s) {
                    return Err(());
                }
                out.push(s.to_string());
            }
            if out.is_empty() {
                Ok(None)
            } else {
                Ok(Some(Value::Array(
                    out.into_iter().map(Value::String).collect(),
                )))
            }
        }
        "relation" => {
            let arr = value.as_array().ok_or(())?;
            if arr.len() > MAX_RELATION {
                return Err(());
            }
            let mut out = Vec::with_capacity(arr.len());
            for item in arr {
                let s = item.as_str().ok_or(())?;
                if !is_uuid_lower(s) || out.iter().any(|prev| prev == s) {
                    return Err(());
                }
                out.push(s.to_string());
            }
            if out.is_empty() {
                Ok(None)
            } else {
                Ok(Some(Value::Array(
                    out.into_iter().map(Value::String).collect(),
                )))
            }
        }
        "file" => {
            let arr = value.as_array().ok_or(())?;
            if arr.len() > MAX_FILES {
                return Err(());
            }
            let mut out = Vec::with_capacity(arr.len());
            for item in arr {
                let s = item.as_str().ok_or(())?;
                let Some(uuid_part) = s.strip_prefix("tbox:") else {
                    return Err(());
                };
                if !is_uuid_lower(uuid_part) || out.iter().any(|prev| prev == s) {
                    return Err(());
                }
                out.push(s.to_string());
            }
            if out.is_empty() {
                Ok(None)
            } else {
                Ok(Some(Value::Array(
                    out.into_iter().map(Value::String).collect(),
                )))
            }
        }
        "person" => {
            let s = value.as_str().ok_or(())?;
            if !is_valid_username_token(s) {
                return Err(());
            }
            Ok(Some(Value::String(s.to_string())))
        }
        _ => Err(()),
    }
}

pub fn display_value(prop: &PropDef, value: Option<&Value>) -> Option<String> {
    let val = value?;
    if val.is_null() {
        return None;
    }
    match prop.prop_type.as_str() {
        "checkbox" => Some(
            if val.as_bool() == Some(true) {
                "예"
            } else {
                "아니오"
            }
            .to_string(),
        ),
        "date" => {
            let start = val.get("start").and_then(Value::as_str).unwrap_or("");
            match val.get("end").and_then(Value::as_str) {
                Some(end) => Some(format!("{start} ~ {end}")),
                None => Some(start.to_string()),
            }
        }
        "multi_select" => {
            let items: Vec<String> = val
                .as_array()
                .map(|arr| {
                    arr.iter()
                        .filter_map(|x| x.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();
            Some(items.join(", "))
        }
        "relation" => {
            let len = val.as_array().map(|a| a.len()).unwrap_or(0);
            Some(format!("행 {len}개"))
        }
        "file" => {
            let len = val.as_array().map(|a| a.len()).unwrap_or(0);
            Some(format!("파일 {len}개"))
        }
        "number" => {
            if let Some(i) = val.as_i64() {
                Some(i.to_string())
            } else if let Some(u) = val.as_u64() {
                Some(u.to_string())
            } else if let Some(f) = val.as_f64() {
                let s = format!("{f:.6}");
                let trimmed = s.trim_end_matches('0').trim_end_matches('.');
                Some(trimmed.to_string())
            } else {
                Some(String::new())
            }
        }
        _ => {
            let s = val.as_str().map(str::to_string).unwrap_or_else(|| val.to_string());
            if s.chars().count() > 100 {
                let prefix: String = s.chars().take(100).collect();
                Some(format!("{prefix}…"))
            } else {
                Some(s)
            }
        }
    }
}

pub fn prop_shape_ok_val(v: &Value) -> bool {
    let Some(obj) = v.as_object() else {
        return false;
    };
    let Some(key) = obj.get("key").and_then(Value::as_str) else {
        return false;
    };
    if !is_prop_key(key) {
        return false;
    }
    let Some(name_val) = obj.get("name") else {
        return false;
    };
    if clean_name(name_val).is_none() {
        return false;
    }
    let Some(ptype) = obj.get("type").and_then(Value::as_str) else {
        return false;
    };
    if !TYPES.contains(&ptype) {
        return false;
    }
    if key == SECTION_KEY && ptype != "select" {
        return false;
    }
    let needs_options = matches!(ptype, "select" | "multi_select");
    if needs_options != obj.contains_key("options") {
        return false;
    }
    let is_rel = ptype == "relation";
    if is_rel != obj.contains_key("target") {
        return false;
    }
    if is_rel {
        let Some(t) = obj.get("target").and_then(Value::as_str) else {
            return false;
        };
        if !is_uuid_lower(t) {
            return false;
        }
    }
    let mut cleaned_opts: Vec<String> = Vec::new();
    if needs_options {
        let Some(opts_val) = obj.get("options") else {
            return false;
        };
        let Some(opts) = clean_options(opts_val, key == SECTION_KEY) else {
            return false;
        };
        cleaned_opts = opts;
    }
    if let Some(labels_val) = obj.get("option_labels") {
        if key != SECTION_KEY {
            return false;
        }
        let Some(labels_map) = labels_val.as_object() else {
            return false;
        };
        for (val_k, lbl_v) in labels_map {
            if !cleaned_opts.iter().any(|o| o == val_k) || clean_name(lbl_v).is_none() {
                return false;
            }
        }
    }
    if key == SECTION_KEY {
        let labels_map = obj.get("option_labels").and_then(Value::as_object);
        let mapped: Vec<Value> = cleaned_opts
            .iter()
            .map(|o| {
                labels_map
                    .and_then(|m| m.get(o))
                    .cloned()
                    .unwrap_or_else(|| Value::String(o.clone()))
            })
            .collect();
        if clean_options(&Value::Array(mapped), true).is_none() {
            return false;
        }
    }
    true
}

pub fn prop_shape_ok(p: &PropDef) -> bool {
    serde_json::to_value(p).is_ok_and(|v| prop_shape_ok_val(&v))
}

fn ops_for_kind(kind: &str) -> &'static [&'static str] {
    match kind {
        "text" => &["contains", "not_contains", "eq", "empty", "not_empty"],
        "url" | "email" | "phone" => &["contains", "eq", "empty", "not_empty"],
        "number" => &["eq", "ne", "lt", "le", "gt", "ge", "empty", "not_empty"],
        "checkbox" => &["is"],
        "date" => &["on", "before", "after", "empty", "not_empty"],
        "select" => &["eq", "ne", "empty", "not_empty"],
        "multi_select" => &["has", "not_has", "empty", "not_empty"],
        "person" => &["eq", "empty", "not_empty"],
        "relation" => &["has", "empty", "not_empty"],
        "file" => &["empty", "not_empty"],
        "title" => &["contains", "not_contains", "eq"],
        "status" => &["eq", "ne", "empty", "not_empty"],
        "owner" => &["eq"],
        "created" | "updated" => &["before", "after", "on"],
        "due" => &["before", "after", "on", "empty", "not_empty"],
        "verified" => &["eq", "ne"],
        "assignee" => &["eq", "empty", "not_empty"],
        _ => &[],
    }
}

fn filter_frag(frag_key: &str) -> Option<&'static str> {
    Some(match frag_key {
        "due.before" => "p.due_date < CAST({v} AS date)",
        "due.after" => "p.due_date > CAST({v} AS date)",
        "due.on" => "p.due_date = CAST({v} AS date)",
        "due.empty" => "p.due_date IS NULL",
        "due.not_empty" => "p.due_date IS NOT NULL",
        "verified.eq" => "(CASE WHEN p.verified_at IS NULL THEN 'none' WHEN p.verify_expires_at <= now() THEN 'expired' ELSE 'verified' END) = CAST({v} AS text)",
        "verified.ne" => "(CASE WHEN p.verified_at IS NULL THEN 'none' WHEN p.verify_expires_at <= now() THEN 'expired' ELSE 'verified' END) <> CAST({v} AS text)",
        "text.contains" => "strpos(lower(coalesce(p.properties->>CAST({k} AS text), '')), lower(CAST({v} AS text))) > 0",
        "text.not_contains" => "strpos(lower(coalesce(p.properties->>CAST({k} AS text), '')), lower(CAST({v} AS text))) = 0",
        "text.eq" => "p.properties->>CAST({k} AS text) = CAST({v} AS text)",
        "any.empty" => "(p.properties->CAST({k} AS text)) IS NULL",
        "any.not_empty" => "(p.properties->CAST({k} AS text)) IS NOT NULL",
        "number.eq" => "(CASE WHEN jsonb_typeof(p.properties->CAST({k} AS text)) = 'number' THEN (p.properties->>CAST({k} AS text))::numeric END) = CAST({v} AS numeric)",
        "number.ne" => "(CASE WHEN jsonb_typeof(p.properties->CAST({k} AS text)) = 'number' THEN (p.properties->>CAST({k} AS text))::numeric END) IS DISTINCT FROM CAST({v} AS numeric)",
        "number.lt" => "(CASE WHEN jsonb_typeof(p.properties->CAST({k} AS text)) = 'number' THEN (p.properties->>CAST({k} AS text))::numeric END) < CAST({v} AS numeric)",
        "number.le" => "(CASE WHEN jsonb_typeof(p.properties->CAST({k} AS text)) = 'number' THEN (p.properties->>CAST({k} AS text))::numeric END) <= CAST({v} AS numeric)",
        "number.gt" => "(CASE WHEN jsonb_typeof(p.properties->CAST({k} AS text)) = 'number' THEN (p.properties->>CAST({k} AS text))::numeric END) > CAST({v} AS numeric)",
        "number.ge" => "(CASE WHEN jsonb_typeof(p.properties->CAST({k} AS text)) = 'number' THEN (p.properties->>CAST({k} AS text))::numeric END) >= CAST({v} AS numeric)",
        "checkbox.is" => "coalesce(p.properties->>CAST({k} AS text), 'false') = CAST({v} AS text)",
        "date.on" => "left(p.properties->CAST({k} AS text)->>'start', 10) = CAST({v} AS text)",
        "date.before" => "left(p.properties->CAST({k} AS text)->>'start', 10) < CAST({v} AS text)",
        "date.after" => "left(p.properties->CAST({k} AS text)->>'start', 10) > CAST({v} AS text)",
        "select.eq" => "p.properties->>CAST({k} AS text) = CAST({v} AS text)",
        "select.ne" => "coalesce(p.properties->>CAST({k} AS text), '') <> CAST({v} AS text)",
        "multi_select.has" => "jsonb_exists(coalesce(p.properties->CAST({k} AS text), '[]'::jsonb), CAST({v} AS text))",
        "multi_select.not_has" => "NOT jsonb_exists(coalesce(p.properties->CAST({k} AS text), '[]'::jsonb), CAST({v} AS text))",
        "relation.has" => "jsonb_exists(coalesce(p.properties->CAST({k} AS text), '[]'::jsonb), CAST({v} AS text))",
        "person.eq" => "p.properties->>CAST({k} AS text) = CAST({v} AS text)",
        "title.contains" => "strpos(lower(p.title), lower(CAST({v} AS text))) > 0",
        "title.not_contains" => "strpos(lower(p.title), lower(CAST({v} AS text))) = 0",
        "title.eq" => "p.title = CAST({v} AS text)",
        "status.eq" => "p.status = CAST({v} AS text)",
        "status.ne" => "p.status IS DISTINCT FROM CAST({v} AS text)",
        "status.empty" => "p.status IS NULL",
        "status.not_empty" => "p.status IS NOT NULL",
        "owner.eq" => "owner.username = CAST({v} AS text)",
        "created.before" => "p.created_at < CAST({v} AS date)",
        "created.after" => "p.created_at >= CAST({v} AS date) + 1",
        "created.on" => "CAST(p.created_at AS date) = CAST({v} AS date)",
        "updated.before" => "p.updated_at < CAST({v} AS date)",
        "updated.after" => "p.updated_at >= CAST({v} AS date) + 1",
        "updated.on" => "CAST(p.updated_at AS date) = CAST({v} AS date)",
        "assignee.eq" => "p.assignee_id = (SELECT au.id FROM public.users au WHERE au.username = CAST({v} AS text))",
        "assignee.empty" => "p.assignee_id IS NULL",
        "assignee.not_empty" => "p.assignee_id IS NOT NULL",
        _ => return None,
    })
}

fn sort_frag(kind: &str) -> Option<&'static str> {
    Some(match kind {
        "due" => "p.due_date",
        "verified" => "CASE WHEN p.verified_at IS NULL THEN 'none' WHEN p.verify_expires_at <= now() THEN 'expired' ELSE 'verified' END",
        "text" | "url" | "email" | "phone" | "select" | "person" | "multi_select" => {
            "lower(p.properties->>CAST({k} AS text))"
        }
        "number" => "(CASE WHEN jsonb_typeof(p.properties->CAST({k} AS text)) = 'number' THEN (p.properties->>CAST({k} AS text))::numeric END)",
        "checkbox" => "coalesce(p.properties->>CAST({k} AS text), 'false')",
        "date" => "(p.properties->CAST({k} AS text)->>'start')",
        "title" => "lower(p.title)",
        "status" => "array_position(ARRAY['todo','doing','review','done','hold']::text[], p.status)",
        "owner" => "owner.username",
        "created" => "p.created_at",
        "updated" => "p.updated_at",
        "assignee" => "(SELECT au.username FROM public.users au WHERE au.id = p.assignee_id)",
        _ => return None,
    })
}

fn kind_of<'a>(name: &str, schema: &'a [PropDef]) -> Result<(String, Option<&'a PropDef>), &'static str> {
    if BUILTINS.contains(&name) {
        return Ok((name.to_string(), None));
    }
    if !is_prop_key(name) {
        return Err("prop");
    }
    let prop = find_prop(schema, name).ok_or("prop")?;
    Ok((prop.prop_type.clone(), Some(prop)))
}

fn filter_value(kind: &str, prop: Option<&PropDef>, v: Option<&Value>) -> Result<String, &'static str> {
    let val = v.ok_or("value")?;
    match kind {
        "number" => {
            let n = val.as_number().ok_or("value")?;
            let f = n.as_f64().ok_or("value")?;
            if !f.is_finite() {
                return Err("value");
            }
            Ok(n.to_string())
        }
        "checkbox" => {
            let b = val.as_bool().ok_or("value")?;
            Ok(if b { "true" } else { "false" }.to_string())
        }
        "date" | "due" | "created" | "updated" => {
            let s = val.as_str().ok_or("value")?;
            clean_day(s).ok_or("value")
        }
        "verified" => {
            let s = val.as_str().ok_or("value")?;
            if !matches!(s, "none" | "expired" | "verified") {
                return Err("value");
            }
            Ok(s.to_string())
        }
        "assignee" => {
            let s = val.as_str().ok_or("value")?;
            if !is_valid_username_token(s) {
                return Err("value");
            }
            Ok(s.to_string())
        }
        "status" => {
            let s = val.as_str().ok_or("value")?;
            if !COMMUNITY_STATUSES.contains(&s) {
                return Err("value");
            }
            Ok(s.to_string())
        }
        "relation" => {
            let s = val.as_str().ok_or("value")?;
            if !is_uuid_lower(s) {
                return Err("value");
            }
            Ok(s.to_string())
        }
        "select" | "multi_select" => {
            let s = val.as_str().ok_or("value")?;
            let opts = prop.and_then(|p| p.options.as_deref()).unwrap_or(&[]);
            if !opts.iter().any(|o| o == s) {
                return Err("value");
            }
            Ok(s.to_string())
        }
        _ => {
            let s = val.as_str().ok_or("value")?;
            if s.is_empty() || s.chars().count() > 200 || s.chars().any(is_unicode_c) {
                return Err("value");
            }
            Ok(s.to_string())
        }
    }
}

pub fn compile_filter_parts(
    filter: Option<&Value>,
    schema: &[PropDef],
) -> Result<Vec<FilterPart>, &'static str> {
    let Some(fval) = filter else {
        return Ok(Vec::new());
    };
    if fval.is_null() {
        return Ok(Vec::new());
    }
    if let Some(arr) = fval.as_array() {
        if arr.is_empty() {
            return Ok(Vec::new());
        }
        return Err("filter shape");
    }
    let obj = fval.as_object().ok_or("filter shape")?;
    if obj.len() != 1 || !obj.contains_key("and") {
        return Err("filter shape");
    }
    let conds = obj.get("and").and_then(Value::as_array).ok_or("filter shape")?;
    if conds.len() > MAX_FILTERS {
        return Err("filter shape");
    }

    let mut out = Vec::with_capacity(conds.len());
    for c in conds {
        let cobj = c.as_object().ok_or("condition shape")?;
        if cobj
            .keys()
            .any(|k| k != "prop" && k != "op" && k != "value")
        {
            return Err("condition shape");
        }
        let prop_name = cobj
            .get("prop")
            .and_then(Value::as_str)
            .ok_or("condition shape")?;
        let op = cobj
            .get("op")
            .and_then(Value::as_str)
            .ok_or("condition shape")?;
        let (kind, prop) = kind_of(prop_name, schema)?;
        if !ops_for_kind(&kind).contains(&op) {
            return Err("op");
        }
        let exact_key = format!("{kind}.{op}");
        let frag = if let Some(f) = filter_frag(&exact_key) {
            f
        } else if matches!(op, "empty" | "not_empty") {
            let any_key = format!("any.{op}");
            filter_frag(&any_key).ok_or("op")?
        } else if matches!(kind.as_str(), "url" | "email" | "phone") {
            let txt_key = format!("text.{op}");
            filter_frag(&txt_key).ok_or("op")?
        } else {
            return Err("op");
        };

        let key_bind = if frag.contains("{k}") {
            Some(prop_name.to_string())
        } else {
            None
        };
        let val_bind = if frag.contains("{v}") {
            Some(filter_value(&kind, prop, cobj.get("value"))?)
        } else {
            None
        };
        out.push(FilterPart {
            frag,
            key_bind,
            val_bind,
        });
    }
    Ok(out)
}

pub fn compile_sort_parts(
    sort: Option<&Value>,
    schema: &[PropDef],
) -> Result<Vec<SortPart>, &'static str> {
    let Some(sval) = sort else {
        return Ok(Vec::new());
    };
    if sval.is_null() {
        return Ok(Vec::new());
    }
    let arr = sval.as_array().ok_or("sort shape")?;
    if arr.is_empty() {
        return Ok(Vec::new());
    }
    if arr.len() > MAX_SORTS {
        return Err("sort shape");
    }

    let mut out = Vec::with_capacity(arr.len());
    for s in arr {
        let sobj = s.as_object().ok_or("sort")?;
        if sobj.keys().any(|k| k != "prop" && k != "dir") {
            return Err("sort");
        }
        let prop_name = sobj.get("prop").and_then(Value::as_str).ok_or("sort")?;
        let dir = match sobj.get("dir") {
            None => "asc",
            Some(dv) => dv.as_str().ok_or("sort")?,
        };
        if !matches!(dir, "asc" | "desc") {
            return Err("sort");
        }
        let (kind, _) = kind_of(prop_name, schema)?;
        let frag = sort_frag(&kind).ok_or("sort")?;
        let key_bind = if frag.contains("{k}") {
            Some(prop_name.to_string())
        } else {
            None
        };
        out.push(SortPart {
            frag,
            key_bind,
            desc: dir == "desc",
        });
    }
    Ok(out)
}

pub fn push_template_binds<'a>(
    qb: &mut QueryBuilder<'a, Postgres>,
    template: &'a str,
    pairs: &[(&'static str, String)],
) {
    let mut rest = template;
    while !rest.is_empty() {
        let mut earliest: Option<(usize, &'static str, &str)> = None;
        for (marker, val) in pairs {
            if let Some(idx) = rest.find(marker) {
                if earliest.is_none_or(|(best_idx, _, _)| idx < best_idx) {
                    earliest = Some((idx, *marker, val.as_str()));
                }
            }
        }
        match earliest {
            Some((idx, marker, val)) => {
                if idx > 0 {
                    qb.push(&rest[..idx]);
                }
                qb.push_bind(val.to_string());
                rest = &rest[idx + marker.len()..];
            }
            None => {
                qb.push(rest);
                break;
            }
        }
    }
}

pub fn push_filter_sql(qb: &mut QueryBuilder<'_, Postgres>, parts: &[FilterPart]) {
    if parts.is_empty() {
        qb.push("TRUE");
        return;
    }
    for (idx, part) in parts.iter().enumerate() {
        if idx > 0 {
            qb.push(" AND ");
        }
        qb.push("(");
        let mut pairs: Vec<(&'static str, String)> = Vec::new();
        if let Some(ref k) = part.key_bind {
            pairs.push(("{k}", k.clone()));
        }
        if let Some(ref v) = part.val_bind {
            pairs.push(("{v}", v.clone()));
        }
        push_template_binds(qb, part.frag, &pairs);
        qb.push(")");
    }
}

pub fn push_sort_sql(qb: &mut QueryBuilder<'_, Postgres>, parts: &[SortPart]) {
    qb.push(" ORDER BY ");
    for part in parts {
        if let Some(ref k) = part.key_bind {
            push_template_binds(qb, part.frag, &[("{k}", k.clone())]);
        } else {
            qb.push(part.frag);
        }
        qb.push(if part.desc {
            " DESC NULLS LAST, "
        } else {
            " ASC NULLS LAST, "
        });
    }
    qb.push("p.position, p.id");
}

pub fn view_fields(vtype: &str) -> &'static [&'static str] {
    match vtype {
        "form" => &[
            "name",
            "type",
            "filter",
            "sort",
            "hidden",
            "is_default",
            "visible_cols",
            "sub_group_by",
            "collapsed_subtasks",
            "questions",
            "intro",
            "audience",
            "anonymous",
            "open",
            "notify",
            "public",
        ],
        "calendar" => &[
            "name",
            "type",
            "filter",
            "sort",
            "hidden",
            "is_default",
            "visible_cols",
            "sub_group_by",
            "collapsed_subtasks",
            "date_prop",
            "mode",
        ],
        "timeline" | "gantt" => &[
            "name",
            "type",
            "filter",
            "sort",
            "hidden",
            "is_default",
            "visible_cols",
            "sub_group_by",
            "collapsed_subtasks",
            "date_prop",
            "depends_prop",
            "scale",
        ],
        "chart" => &[
            "name",
            "type",
            "filter",
            "sort",
            "hidden",
            "is_default",
            "visible_cols",
            "sub_group_by",
            "collapsed_subtasks",
            "kind",
            "group_by",
            "bucket",
            "aggregate",
            "on_prop",
        ],
        "board" | "list" => &[
            "name",
            "type",
            "filter",
            "sort",
            "hidden",
            "is_default",
            "visible_cols",
            "sub_group_by",
            "collapsed_subtasks",
            "group_by",
        ],
        _ => BASE_VIEW_FIELDS,
    }
}

pub fn date_prop_ok(key: &str, schema: &[PropDef]) -> bool {
    key == "due" || find_prop(schema, key).is_some_and(|p| p.prop_type == "date")
}

pub fn group_kind(key: &str, schema: &[PropDef]) -> Option<&'static str> {
    match key {
        "status" => Some("status"),
        "owner" => Some("owner"),
        "verified" => Some("verified"),
        "due" => Some("date"),
        _ => match find_prop(schema, key).map(|p| p.prop_type.as_str()) {
            Some("select") => Some("select"),
            Some("multi_select") => Some("multi_select"),
            Some("checkbox") => Some("checkbox"),
            Some("person") => Some("person"),
            Some("date") => Some("date"),
            _ => None,
        },
    }
}

pub fn date_range(
    key: &str,
    schema: &[PropDef],
    from: &str,
    to: &str,
) -> Result<DateRangeSql, &'static str> {
    if !date_prop_ok(key, schema) || clean_day(from).is_none() || clean_day(to).is_none() || from > to
    {
        return Err("bad_date_range");
    }
    let from_d = NaiveDate::parse_from_str(from, "%Y-%m-%d").map_err(|_| "bad_date_range")?;
    let to_d = NaiveDate::parse_from_str(to, "%Y-%m-%d").map_err(|_| "bad_date_range")?;
    if to_d.signed_duration_since(from_d).num_days() > 399 {
        return Err("bad_date_range");
    }
    if key == "due" {
        Ok(DateRangeSql {
            sql: "p.due_date <= CAST({to} AS date) AND p.due_date >= CAST({from} AS date)",
            key_bind: None,
            from: from.to_string(),
            to: to.to_string(),
        })
    } else {
        Ok(DateRangeSql {
            sql: "left(p.properties->CAST({k} AS text)->>'start',10) <= CAST({to} AS text) AND left(coalesce(p.properties->CAST({k} AS text)->>'end',p.properties->CAST({k} AS text)->>'start'),10) >= CAST({from} AS text)",
            key_bind: Some(key.to_string()),
            from: from.to_string(),
            to: to.to_string(),
        })
    }
}

pub fn push_date_range_sql(qb: &mut QueryBuilder<'_, Postgres>, range: &DateRangeSql) {
    let mut pairs = vec![("{from}", range.from.clone()), ("{to}", range.to.clone())];
    if let Some(ref k) = range.key_bind {
        pairs.push(("{k}", k.clone()));
    }
    push_template_binds(qb, range.sql, &pairs);
}

fn clean_view_options(
    raw: &Map<String, Value>,
    vtype: &str,
    schema: &[PropDef],
) -> Option<Map<String, Value>> {
    let mut out = Map::new();
    match vtype {
        "form" => {
            let qs = raw.get("questions").and_then(Value::as_array)?;
            if qs.is_empty() || qs.len() > 30 {
                return None;
            }
            let mut clean_qs = Vec::with_capacity(qs.len());
            let mut seen: HashMap<String, (PropDef, bool)> = HashMap::new();
            for qv in qs {
                let q = qv.as_object()?;
                if q.keys()
                    .any(|k| k != "prop" && k != "required" && k != "show_if")
                {
                    return None;
                }
                let qprop = q.get("prop").and_then(Value::as_str)?;
                let req = q.get("required").and_then(Value::as_bool)?;
                if seen.contains_key(qprop) {
                    return None;
                }
                let prop = if qprop == "title" {
                    PropDef {
                        key: "title".to_string(),
                        name: "제목".to_string(),
                        prop_type: "text".to_string(),
                        options: None,
                        option_labels: None,
                        target: None,
                        depends: None,
                    }
                } else {
                    find_prop(schema, qprop)?.clone()
                };
                if !FORM_TYPES.contains(&prop.prop_type.as_str()) {
                    return None;
                }
                let mut one = json!({ "prop": qprop, "required": req });
                let mut is_cond = false;
                if let Some(cond_val) = q.get("show_if") {
                    let cond = cond_val.as_object()?;
                    if cond.keys().any(|k| k != "prop" && k != "equals") || !cond.contains_key("equals")
                    {
                        return None;
                    }
                    let cprop = cond.get("prop").and_then(Value::as_str)?;
                    let cequals = cond.get("equals")?;
                    let (parent_def, parent_cond) = seen.get(cprop)?;
                    if *parent_cond {
                        return None;
                    }
                    if !matches!(parent_def.prop_type.as_str(), "select" | "checkbox") {
                        return None;
                    }
                    let Ok(Some(clean_eq)) = clean_value(parent_def, cequals) else {
                        return None;
                    };
                    if let Some(om) = one.as_object_mut() {
                        om.insert(
                            "show_if".to_string(),
                            json!({ "prop": cprop, "equals": clean_eq }),
                        );
                    }
                    is_cond = true;
                }
                clean_qs.push(one);
                seen.insert(qprop.to_string(), (prop, is_cond));
            }

            let intro = match raw.get("intro") {
                None | Some(Value::Null) => String::new(),
                Some(v) => {
                    let s = v.as_str()?;
                    if s.chars().count() > 500 || s.chars().any(|c| c != '\n' && is_unicode_c(c)) {
                        return None;
                    }
                    s.to_string()
                }
            };
            let audience = match raw.get("audience") {
                None | Some(Value::Null) => "readers",
                Some(v) => {
                    let s = v.as_str()?;
                    if !matches!(s, "readers" | "internal") {
                        return None;
                    }
                    s
                }
            };
            let mut flags = HashMap::new();
            for (fk, def_val) in [
                ("anonymous", false),
                ("open", false),
                ("notify", true),
                ("public", false),
            ] {
                if let Some(fv) = raw.get(fk) {
                    flags.insert(fk, fv.as_bool()?);
                } else {
                    flags.insert(fk, def_val);
                }
            }
            out.insert("questions".to_string(), Value::Array(clean_qs));
            out.insert("intro".to_string(), Value::String(intro));
            out.insert("audience".to_string(), Value::String(audience.to_string()));
            out.insert("anonymous".to_string(), Value::Bool(flags["anonymous"]));
            out.insert("open".to_string(), Value::Bool(flags["open"]));
            out.insert("notify".to_string(), Value::Bool(flags["notify"]));
            out.insert("public".to_string(), Value::Bool(flags["public"]));
        }
        "calendar" | "timeline" | "gantt" => {
            let key = raw.get("date_prop").and_then(Value::as_str).unwrap_or("due");
            if !date_prop_ok(key, schema) {
                return None;
            }
            out.insert("date_prop".to_string(), Value::String(key.to_string()));
            if vtype == "calendar" {
                let mode = match raw.get("mode") {
                    None | Some(Value::Null) => "month",
                    Some(v) => {
                        let s = v.as_str()?;
                        if !matches!(s, "month" | "week") {
                            return None;
                        }
                        s
                    }
                };
                out.insert("mode".to_string(), Value::String(mode.to_string()));
            } else {
                let scale = match raw.get("scale") {
                    None | Some(Value::Null) => "month",
                    Some(v) => {
                        let s = v.as_str()?;
                        if !matches!(s, "month" | "week" | "quarter") {
                            return None;
                        }
                        s
                    }
                };
                out.insert("scale".to_string(), Value::String(scale.to_string()));
                if let Some(dp_val) = raw.get("depends_prop") {
                    if !dp_val.is_null() {
                        let dp = dp_val.as_str()?;
                        let prop = find_prop(schema, dp)?;
                        if prop.prop_type != "relation" || prop.depends != Some(true) {
                            return None;
                        }
                        out.insert("depends_prop".to_string(), Value::String(dp.to_string()));
                    }
                }
            }
        }
        "chart" => {
            let kind = raw.get("kind").and_then(Value::as_str)?;
            if !matches!(kind, "bar" | "line" | "donut" | "number") {
                return None;
            }
            let agg = raw.get("aggregate").and_then(Value::as_str)?;
            if !matches!(agg, "count" | "sum" | "avg") {
                return None;
            }
            out.insert("kind".to_string(), Value::String(kind.to_string()));
            out.insert("aggregate".to_string(), Value::String(agg.to_string()));
            if let Some(op_val) = raw.get("on_prop") {
                if !op_val.is_null() {
                    let on_prop = op_val.as_str()?;
                    let prop = find_prop(schema, on_prop)?;
                    if prop.prop_type != "number" {
                        return None;
                    }
                    out.insert("on_prop".to_string(), Value::String(on_prop.to_string()));
                }
            }
            if agg != "count" && !out.contains_key("on_prop") {
                return None;
            }
            if let Some(gb_val) = raw.get("group_by") {
                if !gb_val.is_null() {
                    let gb = gb_val.as_str()?;
                    let gk = group_kind(gb, schema)?;
                    out.insert("group_by".to_string(), Value::String(gb.to_string()));
                    if gk == "date" {
                        let bucket = match raw.get("bucket") {
                            None | Some(Value::Null) => "month",
                            Some(v) => {
                                let s = v.as_str()?;
                                if !matches!(s, "day" | "week" | "month") {
                                    return None;
                                }
                                s
                            }
                        };
                        out.insert("bucket".to_string(), Value::String(bucket.to_string()));
                    } else if raw.get("bucket").is_some_and(|b| !b.is_null()) {
                        return None;
                    }
                } else if raw.get("bucket").is_some_and(|b| !b.is_null()) {
                    return None;
                }
            } else if raw.get("bucket").is_some_and(|b| !b.is_null()) {
                return None;
            }
        }
        "board" | "list" => {
            if let Some(gb_val) = raw.get("group_by") {
                if !gb_val.is_null() {
                    let gb = gb_val.as_str()?;
                    let ok = matches!(gb, "status" | "assignee")
                        || find_prop(schema, gb).is_some_and(|p| p.prop_type == "select");
                    if !ok {
                        return None;
                    }
                    out.insert("group_by".to_string(), Value::String(gb.to_string()));
                }
            }
        }
        _ => {}
    }
    Some(out)
}

pub fn clean_view(raw: &Value, schema: &[PropDef]) -> Option<Value> {
    let obj = raw.as_object()?;
    let vtype = obj.get("type").and_then(Value::as_str)?;
    if !VIEW_TYPES.contains(&vtype) {
        return None;
    }
    let allowed = view_fields(vtype);
    if obj.keys().any(|k| !allowed.contains(&k.as_str())) {
        return None;
    }
    let name = clean_name(obj.get("name")?)?;
    let extra = clean_view_options(obj, vtype, schema)?;

    let mut out = Map::new();
    out.insert("name".to_string(), Value::String(name));
    out.insert("type".to_string(), Value::String(vtype.to_string()));
    for (k, v) in extra {
        out.insert(k, v);
    }

    if let Some(fval) = obj.get("filter") {
        let non_empty = !fval.is_null() && fval.as_array().is_none_or(|a| !a.is_empty());
        if non_empty {
            compile_filter_parts(Some(fval), schema).ok()?;
            let conds = fval.get("and").and_then(Value::as_array)?;
            let mut clean_conds = Vec::with_capacity(conds.len());
            for c in conds {
                let cobj = c.as_object()?;
                let prop = cobj.get("prop")?.as_str()?;
                let op = cobj.get("op")?.as_str()?;
                let mut one = json!({ "prop": prop, "op": op });
                if !matches!(op, "empty" | "not_empty") {
                    if let Some(val) = cobj.get("value") {
                        if val.is_string() || val.is_number() || val.is_boolean() {
                            if let Some(m) = one.as_object_mut() {
                                m.insert("value".to_string(), val.clone());
                            }
                        }
                    }
                }
                clean_conds.push(one);
            }
            out.insert("filter".to_string(), json!({ "and": clean_conds }));
        }
    }

    if let Some(sval) = obj.get("sort") {
        let non_empty = !sval.is_null() && sval.as_array().is_none_or(|a| !a.is_empty());
        if non_empty {
            compile_sort_parts(Some(sval), schema).ok()?;
            let arr = sval.as_array()?;
            let mut clean_sorts = Vec::with_capacity(arr.len());
            for s in arr {
                let sobj = s.as_object()?;
                let prop = sobj.get("prop")?.as_str()?;
                let dir = sobj.get("dir").and_then(Value::as_str).unwrap_or("asc");
                clean_sorts.push(json!({ "prop": prop, "dir": dir }));
            }
            out.insert("sort".to_string(), Value::Array(clean_sorts));
        }
    }

    if let Some(hval) = obj.get("hidden") {
        if !hval.is_null() {
            let arr = hval.as_array()?;
            if arr.len() > MAX_PROPS {
                return None;
            }
            let mut dedup = Vec::with_capacity(arr.len());
            for item in arr {
                let k = item.as_str()?;
                find_prop(schema, k)?;
                if !dedup.iter().any(|x| x == k) {
                    dedup.push(k.to_string());
                }
            }
            out.insert(
                "hidden".to_string(),
                Value::Array(dedup.into_iter().map(Value::String).collect()),
            );
        }
    }

    if let Some(is_def) = obj.get("is_default") {
        if !is_def.is_null() {
            out.insert("is_default".to_string(), Value::Bool(is_def.as_bool()?));
        }
    }
    if let Some(cs) = obj.get("collapsed_subtasks") {
        if !cs.is_null() {
            out.insert("collapsed_subtasks".to_string(), Value::Bool(cs.as_bool()?));
        }
    }
    if let Some(sg) = obj.get("sub_group_by") {
        if !sg.is_null() {
            let sg_str = sg.as_str()?.trim();
            let ok = sg_str.is_empty()
                || matches!(sg_str, "status" | "assignee" | "section")
                || find_prop(schema, sg_str).is_some_and(|p| p.prop_type == "select");
            if !ok {
                return None;
            }
            if !sg_str.is_empty() {
                out.insert("sub_group_by".to_string(), Value::String(sg_str.to_string()));
            }
        }
    }
    if let Some(vc) = obj.get("visible_cols") {
        if !vc.is_null() {
            let arr = vc.as_array()?;
            if arr.len() > MAX_PROPS + BUILTINS.len() {
                return None;
            }
            let mut cols = Vec::with_capacity(arr.len());
            for item in arr {
                let k = item.as_str()?;
                if !BUILTINS.contains(&k) && find_prop(schema, k).is_none() && k != "start" {
                    return None;
                }
                if !cols.iter().any(|x| x == k) {
                    cols.push(k.to_string());
                }
            }
            out.insert(
                "visible_cols".to_string(),
                Value::Array(cols.into_iter().map(Value::String).collect()),
            );
        }
    }

    let out_val = Value::Object(out);
    let encoded = serde_json::to_string(&out_val).ok()?;
    if encoded.len() > MAX_VIEW_JSON_BYTES {
        return None;
    }
    Some(out_val)
}

pub fn project_preset(
    schema_in: &[PropDef],
    views_in: &[Value],
) -> Result<ProjectPresetResult, &'static str> {
    let mut schema = schema_in.to_vec();
    let mut added_prop = false;
    if find_prop(&schema, SECTION_KEY).is_none() {
        if schema.len() >= MAX_PROPS {
            return Err("too_many_props");
        }
        let sec = project_section_prop();
        if !name_free(&schema, &sec.name, None) {
            return Err("name_taken");
        }
        schema.push(sec);
        added_prop = true;
    }

    let mut have = HashSet::new();
    for v in views_in {
        if let Some(n) = v.get("name").and_then(Value::as_str) {
            have.insert(ascii_lower(n));
        }
    }

    let mut views = views_in.to_vec();
    let mut added_views = Vec::new();
    for raw in project_views_raw() {
        let name = raw
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        if have.contains(&ascii_lower(&name)) {
            continue;
        }
        let Some(mut clean) = clean_view(&raw, &schema) else {
            return Err("bad_preset");
        };
        if let Some(obj) = clean.as_object_mut() {
            obj.insert("id".to_string(), Value::String(new_view_id()));
        }
        views.push(clean);
        added_views.push(name);
    }
    if views.len() > MAX_VIEWS {
        return Err("too_many_views");
    }

    Ok(ProjectPresetResult {
        schema,
        views,
        added_prop,
        added_views,
    })
}

pub fn compile_summary(schema: &[PropDef]) -> CompiledSummary {
    let mut parts = Vec::new();
    let mut binds = Vec::new();
    let mut meta = Vec::new();
    let mut needs_today = false;

    for (i, p) in schema.iter().enumerate() {
        let mut kinds = vec!["filled"];
        if p.prop_type == "number" {
            kinds.push("sum");
            kinds.push("avg");
        } else if p.prop_type == "checkbox" {
            kinds = vec!["checked"];
        } else if p.prop_type == "date" {
            kinds.push("next");
        }
        let alias = format!("a{i}");
        for kind in &kinds {
            let expr = match *kind {
                "filled" => {
                    binds.push(p.key.clone());
                    format!("count(p.properties->CAST({{k}} AS text))::bigint AS {alias}_filled")
                }
                "sum" => {
                    binds.push(p.key.clone());
                    format!("sum(CASE WHEN jsonb_typeof(p.properties->CAST({{k}} AS text)) = 'number' THEN (p.properties->>CAST({{k}} AS text))::numeric END)::double precision AS {alias}_sum")
                }
                "avg" => {
                    binds.push(p.key.clone());
                    format!("avg(CASE WHEN jsonb_typeof(p.properties->CAST({{k}} AS text)) = 'number' THEN (p.properties->>CAST({{k}} AS text))::numeric END)::double precision AS {alias}_avg")
                }
                "checked" => {
                    binds.push(p.key.clone());
                    format!("count(*) FILTER (WHERE p.properties->>CAST({{k}} AS text) = 'true')::bigint AS {alias}_checked")
                }
                "next" => {
                    binds.push(p.key.clone());
                    needs_today = true;
                    format!("min(left(p.properties->CAST({{k}} AS text)->>'start', 10)) FILTER (WHERE left(p.properties->CAST({{k}} AS text)->>'start', 10) >= CAST({{today}} AS text)) AS {alias}_next")
                }
                _ => continue,
            };
            parts.push(expr);
        }
        meta.push(SummaryMeta {
            key: p.key.clone(),
            alias,
            kinds,
        });
    }

    CompiledSummary {
        select_sql: if parts.is_empty() {
            String::new()
        } else {
            format!(", {}", parts.join(", "))
        },
        binds,
        needs_today,
        meta,
    }
}

pub fn push_summary_select(
    qb: &mut QueryBuilder<'_, Postgres>,
    compiled: &CompiledSummary,
    today: &str,
) {
    if compiled.select_sql.is_empty() {
        return;
    }
    let mut rest = compiled.select_sql.as_str();
    let mut bind_idx = 0usize;
    while !rest.is_empty() {
        let k_pos = rest.find("{k}");
        let t_pos = rest.find("{today}");
        match (k_pos, t_pos) {
            (Some(kp), Some(tp)) if kp < tp => {
                if kp > 0 {
                    qb.push(&rest[..kp]);
                }
                qb.push_bind(compiled.binds[bind_idx].clone());
                bind_idx += 1;
                rest = &rest[kp + 3..];
            }
            (Some(kp), None) => {
                if kp > 0 {
                    qb.push(&rest[..kp]);
                }
                qb.push_bind(compiled.binds[bind_idx].clone());
                bind_idx += 1;
                rest = &rest[kp + 3..];
            }
            (_, Some(tp)) => {
                if tp > 0 {
                    qb.push(&rest[..tp]);
                }
                qb.push_bind(today.to_string());
                rest = &rest[tp + 7..];
            }
            (None, None) => {
                qb.push(rest);
                break;
            }
        }
    }
}

// ─── JSON / Row Conversion Helpers ───────────────────────────────────────────

pub fn to_auth_user_from_row(u: &UserRow) -> AuthUser {
    AuthUser::from(u)
}

pub fn to_auth_page_row(r: &PageRow) -> AuthPageRow {
    AuthPageRow {
        id: r.id,
        space_id: r.space_id,
        space_kind: r.space_kind.clone(),
        space_owner_user_id: r.space_owner_user_id,
        space_team_id: r.space_team_id,
        space_owner_team_id: r.owner_team_id,
        space_access_level: Some(r.space_access_level.clone()),
        space_is_active: r.space_is_active,
        space_board_kind: r.space_board_kind.clone().unwrap_or_default(),
        space_area: r.space_area.clone(),
        author_id: r.author_id,
        visibility: r.visibility.clone(),
        published_from: r.published_from.clone(),
        published_at: r.published_at,
        published_board_id: r.published_board_id,
        pub_kind: r.pub_kind.clone(),
        pub_access_level: r.pub_access_level.clone(),
        pub_team_id: r.pub_team_id,
        pub_is_active: r.pub_is_active.unwrap_or(true),
        pub_board_kind: r.pub_board_kind.clone(),
        pub_area: r.pub_area.clone(),
        deleted_at: r.deleted_at,
        hidden_at: r.hidden_at,
        purged_at: r.purged_at,
        share_level: r.share_level.clone(),
        share_user_id: r.share_user_id,
        database_id: r.database_id,
        dbself_public_id: r.db_self_public_id.map(|u| u.to_string()),
        dbself_purpose: r.db_self_purpose.clone(),
        form_view_id: r.form_view_id.clone(),
        form_direct_share: r.form_direct_share,
        web_publish_allowed: r.web_publish_allowed,
        ai_excluded: false,
        ai_allowed_version: r.ai_allowed_version.map(i64::from),
        doc_version: r.doc_version as i64,
        ..Default::default()
    }
}

pub fn format_db_version(ts: chrono::DateTime<Utc>) -> String {
    ts.to_rfc3339_opts(chrono::SecondsFormat::Micros, true)
}

pub fn seoul_today_str() -> String {
    (Utc::now() + Duration::hours(9))
        .date_naive()
        .format("%Y-%m-%d")
        .to_string()
}

pub fn seoul_now_hm() -> String {
    (Utc::now() + Duration::hours(9))
        .format("%Y-%m-%d %H:%M")
        .to_string()
}

pub fn community_db_schema_of(raw: Option<&Value>) -> Vec<PropDef> {
    let Some(arr) = raw.and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in arr {
        if prop_shape_ok_val(item) {
            if let Ok(p) = serde_json::from_value::<PropDef>(item.clone()) {
                out.push(p);
            }
        }
    }
    out
}

pub fn community_db_views_of(raw: Option<&Value>, schema: &[PropDef]) -> Vec<Value> {
    let Some(arr) = raw.and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for v in arr {
        let Some(obj) = v.as_object() else {
            continue;
        };
        let Some(id) = obj.get("id").and_then(Value::as_str) else {
            continue;
        };
        if !is_view_id(id) {
            continue;
        }
        let mut without_id = obj.clone();
        without_id.remove("id");
        if let Some(mut cleaned) = clean_view(&Value::Object(without_id), schema) {
            if let Some(cm) = cleaned.as_object_mut() {
                cm.insert("id".to_string(), Value::String(id.to_string()));
            }
            out.push(cleaned);
        }
    }
    out
}

pub fn community_db_values_out(schema: &[PropDef], props: Option<&Value>) -> Map<String, Value> {
    let mut out = Map::new();
    let Some(obj) = props.and_then(Value::as_object) else {
        return out;
    };
    for p in schema {
        if let Some(val) = obj.get(&p.key) {
            if !val.is_null() {
                out.insert(p.key.clone(), val.clone());
            }
        }
    }
    out
}

pub fn community_db_effective(
    view: Option<&Value>,
    req_filter: Option<&Value>,
    req_sort: Option<&Value>,
) -> Result<(Option<Value>, Option<Value>), &'static str> {
    let mut filter = req_filter.cloned();
    if let Some(vf) = view.and_then(|v| v.get("filter")).filter(|v| !v.is_null()) {
        let a = vf
            .get("and")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let b = match req_filter {
            None => Vec::new(),
            Some(rf) if rf.is_null() => Vec::new(),
            Some(rf) => {
                let rmap = rf.as_object().ok_or("filter shape")?;
                if rmap.len() != 1 || !rmap.contains_key("and") {
                    return Err("filter shape");
                }
                rmap.get("and")
                    .and_then(Value::as_array)
                    .ok_or("filter shape")?
                    .clone()
            }
        };
        let mut combined = a;
        combined.extend(b);
        filter = Some(json!({ "and": combined }));
    }
    let sort = match req_sort {
        Some(s) if !s.is_null() => Some(s.clone()),
        _ => view.and_then(|v| v.get("sort")).filter(|v| !v.is_null()).cloned(),
    };
    Ok((filter, sort))
}

pub fn community_db_row_files(props: Option<&Value>, schema_raw: Option<&Value>) -> Vec<Uuid> {
    let schema = community_db_schema_of(schema_raw);
    let Some(vals) = props.and_then(Value::as_object) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for p in schema {
        if p.prop_type == "file" {
            if let Some(arr) = vals.get(&p.key).and_then(Value::as_array) {
                for item in arr {
                    if let Some(u) = item
                        .as_str()
                        .and_then(|s| s.strip_prefix("tbox:"))
                        .and_then(|s| Uuid::parse_str(s).ok())
                    {
                        out.push(u);
                    }
                }
            }
        }
    }
    out
}

pub fn canon_json(v: Option<&Value>) -> String {
    match v {
        None | Some(Value::Null) => "null".to_string(),
        Some(Value::Array(arr)) => {
            let parts: Vec<String> = arr.iter().map(|x| canon_json(Some(x))).collect();
            format!("[{}]", parts.join(","))
        }
        Some(Value::Object(map)) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            let parts: Vec<String> = keys
                .into_iter()
                .map(|k| {
                    format!(
                        "{}:{}",
                        serde_json::to_string(k).unwrap_or_default(),
                        canon_json(map.get(k))
                    )
                })
                .collect();
            format!("{{{}}}", parts.join(","))
        }
        Some(other) => serde_json::to_string(other).unwrap_or_default(),
    }
}

// ─── SQL Helpers ─────────────────────────────────────────────────────────────

pub async fn community_db_row<'e, E>(
    ex: E,
    db_public_id: Uuid,
) -> Result<Option<DbRow>, sqlx::Error>
where
    E: Executor<'e, Database = Postgres>,
{
    sqlx::query_as::<_, DbRow>(
        "SELECT d.id, d.public_id, d.page_id, d.schema, d.views, d.updated_at, \
                d.purpose, d.color, p.public_id AS page_public_id \
           FROM community.databases d \
           JOIN community.pages p ON p.id = d.page_id \
          WHERE d.public_id = $1",
    )
    .bind(db_public_id)
    .fetch_optional(ex)
    .await
}

pub async fn community_db_row_count<'e, E>(ex: E, db_id: i64) -> Result<i64, sqlx::Error>
where
    E: Executor<'e, Database = Postgres>,
{
    sqlx::query_scalar::<_, i64>(
        "SELECT count(*)::bigint FROM community.pages p WHERE p.database_id = $1 AND p.deleted_at IS NULL",
    )
    .bind(db_id)
    .fetch_one(ex)
    .await
}

pub async fn community_project_color_for_space(
    pool: &PgPool,
    viewer: &UserRow,
    perms: &[PermissionSpec],
    space_id: i64,
) -> Result<&'static str, sqlx::Error> {
    let mut qb: QueryBuilder<'_, Postgres> = QueryBuilder::new(
        "SELECT count(*)::bigint \
           FROM community.databases d \
           JOIN community.pages p ON p.id = d.page_id \
           JOIN community.spaces s ON s.id = p.space_id \
           LEFT JOIN public.users owner ON owner.id = s.owner_user_id \
           LEFT JOIN community.spaces pb ON pb.id = p.published_board_id ",
    );
    push_share_rank_join(&mut qb, effective_share_viewer_id(viewer));
    qb.push(" WHERE d.purpose IS NOT NULL AND p.space_id = ");
    qb.push_bind(space_id);
    qb.push(" AND p.deleted_at IS NULL AND ");
    community_visible_pages_where(&mut qb, viewer, perms);
    let n: i64 = qb.build_query_scalar().fetch_one(pool).await?;
    Ok(PROJECT_COLORS[(n.max(0) as usize) % PROJECT_COLORS.len()])
}

pub async fn community_user_by_name(
    pool: &PgPool,
    username: &str,
) -> Result<Option<UserRow>, sqlx::Error> {
    sqlx::query_as::<_, UserRow>(
        "SELECT id, username, password_hash, role, team_id, is_active, failed_count, \
                locked_until, created_at, expires_at, mfa_secret, mfa_enabled, mfa_last_step, \
                updated_at, must_change_password, mfa_setup_required, mfa_recovery_required, \
                password_changed_at, temp_password_issued_at, display_name, high_contrast, invited_account \
           FROM public.users \
          WHERE username = $1",
    )
    .bind(username)
    .fetch_optional(pool)
    .await
}

pub async fn community_user_by_id<'e, E>(ex: E, user_id: i64) -> Result<Option<UserRow>, sqlx::Error>
where
    E: Executor<'e, Database = Postgres>,
{
    sqlx::query_as::<_, UserRow>(
        "SELECT id, username, password_hash, role, team_id, is_active, failed_count, \
                locked_until, created_at, expires_at, mfa_secret, mfa_enabled, mfa_last_step, \
                updated_at, must_change_password, mfa_setup_required, mfa_recovery_required, \
                password_changed_at, temp_password_issued_at, display_name, high_contrast, invited_account \
           FROM public.users \
          WHERE id = $1",
    )
    .bind(user_id)
    .fetch_optional(ex)
    .await
}

pub async fn community_db_person_ok(
    pool: &PgPool,
    username: &str,
    page_public_id: Uuid,
) -> Result<bool, sqlx::Error> {
    let Some(target) = community_user_by_name(pool, username).await? else {
        return Ok(false);
    };
    if !target.is_active {
        return Ok(false);
    }
    let Some(row_for) = community_page_row_nodoc(pool, page_public_id, &target).await? else {
        return Ok(false);
    };
    let perms = load_user_permissions(pool, &target.role).await?;
    let auth_t = to_auth_user_from_row(&target);
    let auth_r = to_auth_page_row(&row_for);
    Ok(decide_mention_target(Some(&auth_t), &auth_r, &perms).0)
}

pub async fn community_db_refs_ok(
    pool: &PgPool,
    prop: &PropDef,
    value: &Value,
    before: Option<&Value>,
    page: &PageRow,
    actor: &UserRow,
    perms: &[PermissionSpec],
) -> Result<bool, sqlx::Error> {
    if prop.prop_type == "relation" {
        let before_set: HashSet<&str> = before
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        let target_db_uuid = prop.target.as_deref().unwrap_or("");
        let auth_u = to_auth_user_from_row(actor);
        for item in value.as_array().into_iter().flatten() {
            let Some(rid_str) = item.as_str() else {
                return Ok(false);
            };
            if before_set.contains(rid_str) {
                continue;
            }
            let Some(rid) = Uuid::parse_str(rid_str).ok() else {
                return Ok(false);
            };
            let Some(r) = community_page_row_nodoc(pool, rid, actor).await? else {
                return Ok(false);
            };
            if r.deleted_at.is_some()
                || r.db_row_public_id.map(|u| u.to_string()).as_deref() != Some(target_db_uuid)
            {
                return Ok(false);
            }
            let auth_r = to_auth_page_row(&r);
            if !decide_page_read(&auth_u, &auth_r, perms).0 {
                return Ok(false);
            }
        }
        return Ok(true);
    }
    if prop.prop_type == "file" {
        let before_set: HashSet<&str> = before
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        let mut new_file_ids = Vec::new();
        for item in value.as_array().into_iter().flatten() {
            let Some(fstr) = item.as_str() else {
                return Ok(false);
            };
            if before_set.contains(fstr) {
                continue;
            }
            let Some(u) = fstr.strip_prefix("tbox:").and_then(|s| Uuid::parse_str(s).ok()) else {
                return Ok(false);
            };
            new_file_ids.push(u);
        }
        if new_file_ids.is_empty() {
            return Ok(true);
        }
        // Validate every newly added file against actor read access and every page audience (5-E).
        #[derive(FromRow)]
        struct FileCheckRow {
            public_id: Uuid,
            access_level: String,
            team_id: Option<i64>,
            uploaded_by: i64,
        }
        let rows = sqlx::query_as::<_, FileCheckRow>(
            "SELECT public_id, access_level, team_id, uploaded_by \
               FROM public.files \
              WHERE public_id = ANY($1) AND deleted_at IS NULL",
        )
        .bind(&new_file_ids)
        .fetch_all(pool)
        .await?;
        let by_id: HashMap<Uuid, FileCheckRow> =
            rows.into_iter().map(|r| (r.public_id, r)).collect();
        let auth_page = to_auth_page_row(page);
        let audiences = authz::page_audiences(&auth_page, None);

        for fid in &new_file_ids {
            let Some(f) = by_id.get(fid) else {
                return Ok(false);
            };
            if !can_read_item(
                &actor.role,
                actor.id,
                actor.team_id,
                perms,
                &f.access_level,
                f.team_id,
                f.uploaded_by,
            ) {
                return Ok(false);
            }
            let meta = authz::FileRefMeta {
                access_level: f.access_level.clone(),
                team_id: f.team_id,
                uploaded_by: Some(f.uploaded_by),
            };
            for aud in &audiences {
                if !authz::fits_file_ref(&meta, aud) {
                    return Ok(false);
                }
            }
        }
        return Ok(true);
    }
    Ok(true)
}

pub async fn community_db_ref_titles(
    pool: &PgPool,
    schema: &[PropDef],
    values_list: &[&Map<String, Value>],
    viewer: &UserRow,
    perms: &[PermissionSpec],
) -> Result<(HashMap<String, LinkTitleOut>, HashMap<String, FileTitleOut>), sqlx::Error> {
    let mut rel_uuids: Vec<Uuid> = Vec::new();
    let mut rel_seen: HashSet<Uuid> = HashSet::new();
    let mut file_uuids: Vec<Uuid> = Vec::new();
    let mut file_seen: HashSet<Uuid> = HashSet::new();

    for p in schema {
        if p.prop_type != "relation" && p.prop_type != "file" {
            continue;
        }
        for vals in values_list {
            let Some(arr) = vals.get(&p.key).and_then(Value::as_array) else {
                continue;
            };
            for item in arr {
                let Some(s) = item.as_str() else {
                    continue;
                };
                if p.prop_type == "relation" {
                    if rel_uuids.len() < 200 {
                        if let Ok(u) = Uuid::parse_str(s) {
                            if rel_seen.insert(u) {
                                rel_uuids.push(u);
                            }
                        }
                    }
                } else if file_uuids.len() < 200 {
                    if let Some(u) = s.strip_prefix("tbox:").and_then(|raw| Uuid::parse_str(raw).ok()) {
                        if file_seen.insert(u) {
                            file_uuids.push(u);
                        }
                    }
                }
            }
        }
    }

    let mut rel_titles = HashMap::new();
    if !rel_uuids.is_empty() {
        #[derive(FromRow)]
        struct RelRow {
            public_id: Uuid,
            title: String,
            icon: Option<String>,
        }
        let mut qb: QueryBuilder<'_, Postgres> = QueryBuilder::new(
            "SELECT p.public_id, p.title, p.icon \
               FROM community.pages p \
               JOIN community.spaces s ON s.id = p.space_id \
               LEFT JOIN public.users owner ON owner.id = s.owner_user_id \
               LEFT JOIN community.spaces pb ON pb.id = p.published_board_id ",
        );
        push_share_rank_join(&mut qb, effective_share_viewer_id(viewer));
        qb.push(" WHERE p.deleted_at IS NULL AND p.public_id = ANY(");
        qb.push_bind(rel_uuids);
        qb.push(") AND ");
        community_visible_pages_where(&mut qb, viewer, perms);
        for r in qb.build_query_as::<RelRow>().fetch_all(pool).await? {
            rel_titles.insert(
                r.public_id.to_string(),
                LinkTitleOut {
                    title: r.title,
                    icon: r.icon,
                },
            );
        }
    }

    let mut file_titles = HashMap::new();
    if !file_uuids.is_empty() {
        #[derive(FromRow)]
        struct FRow {
            public_id: Uuid,
            original_name: String,
            size_bytes: i64,
            mime: String,
            access_level: String,
            team_id: Option<i64>,
            uploaded_by: i64,
            scan_status: String,
            exec_content: bool,
        }
        let rows = sqlx::query_as::<_, FRow>(
            "SELECT f.public_id, f.original_name, f.size_bytes, f.mime, \
                    f.access_level, f.team_id, f.uploaded_by, f.scan_status, f.exec_content \
               FROM public.files f \
              WHERE f.public_id = ANY($1) AND f.deleted_at IS NULL",
        )
        .bind(&file_uuids)
        .fetch_all(pool)
        .await?;
        for f in rows {
            if can_read_item(
                &viewer.role,
                viewer.id,
                viewer.team_id,
                perms,
                &f.access_level,
                f.team_id,
                f.uploaded_by,
            ) {
                file_titles.insert(
                    f.public_id.to_string(),
                    FileTitleOut {
                        name: f.original_name,
                        size: f.size_bytes,
                        image: f.mime.starts_with("image/")
                            && f.scan_status == "clean"
                            && !f.exec_content,
                    },
                );
            }
        }
    }

    Ok((rel_titles, file_titles))
}

pub async fn community_db_values_visible(
    pool: &PgPool,
    schema: &[PropDef],
    props: Option<&Value>,
    viewer: &UserRow,
    perms: &[PermissionSpec],
    rel_titles_opt: Option<&HashMap<String, LinkTitleOut>>,
) -> Result<Map<String, Value>, sqlx::Error> {
    let mut values = community_db_values_out(schema, props);
    let owned_rel;
    let rel_titles = match rel_titles_opt {
        Some(rt) => rt,
        None => {
            owned_rel = community_db_ref_titles(pool, schema, &[&values], viewer, perms)
                .await?
                .0;
            &owned_rel
        }
    };
    for prop in schema {
        if prop.prop_type == "relation" {
            if let Some(arr) = values.get(&prop.key).and_then(Value::as_array) {
                let filtered: Vec<Value> = arr
                    .iter()
                    .filter(|item| item.as_str().is_some_and(|id| rel_titles.contains_key(id)))
                    .cloned()
                    .collect();
                values.insert(prop.key.clone(), Value::Array(filtered));
            }
        }
    }
    Ok(values)
}

#[derive(Debug, Clone, Serialize)]
pub struct TaskDates {
    pub start: Option<String>,
    pub started: Option<String>,
    pub finished: Option<String>,
}

pub async fn community_task_dates(
    pool: &PgPool,
    public_ids: &[Uuid],
) -> Result<HashMap<Uuid, TaskDates>, sqlx::Error> {
    if public_ids.is_empty() {
        return Ok(HashMap::new());
    }
    #[derive(FromRow)]
    struct TdRow {
        public_id: Uuid,
        start_date: Option<NaiveDate>,
        started: Option<String>,
        finished: Option<String>,
    }
    let rows = sqlx::query_as::<_, TdRow>(
        "SELECT p.public_id, p.start_date, \
                to_char((min(e.at) FILTER (WHERE e.to_value = 'doing')) AT TIME ZONE 'Asia/Seoul', 'YYYY-MM-DD') AS started, \
                CASE WHEN p.status = 'done' \
                     THEN to_char((max(e.at) FILTER (WHERE e.to_value = 'done')) AT TIME ZONE 'Asia/Seoul', 'YYYY-MM-DD') END AS finished \
           FROM community.pages p \
           LEFT JOIN community.page_property_events e ON e.page_id = p.id AND e.prop = 'status' \
          WHERE p.public_id = ANY($1) \
          GROUP BY p.id",
    )
    .bind(public_ids)
    .fetch_all(pool)
    .await?;

    let mut out = HashMap::with_capacity(rows.len());
    for r in rows {
        out.insert(
            r.public_id,
            TaskDates {
                start: r.start_date.map(|d| d.format("%Y-%m-%d").to_string()),
                started: r.started,
                finished: r.finished,
            },
        );
    }
    Ok(out)
}

/// Synchronizes `pages.database_id` / `pages.properties` after a move, restore, or handover
/// inside the caller's active transaction (`community_db_sync_row` parity).
pub async fn community_db_sync_row(
    tx: &mut Transaction<'_, Postgres>,
    page_id: i64,
    by_user_id: i64,
) -> Result<(), sqlx::Error> {
    #[derive(FromRow)]
    struct SyncRow {
        database_id: Option<i64>,
        properties: Option<Value>,
        want_db: Option<i64>,
    }
    let Some(r) = sqlx::query_as::<_, SyncRow>(
        "SELECT p.database_id, p.properties, d.id AS want_db \
           FROM community.pages p \
           LEFT JOIN community.databases d ON d.page_id = p.parent_page_id \
          WHERE p.id = $1",
    )
    .bind(page_id)
    .fetch_optional(&mut **tx)
    .await?
    else {
        return Ok(());
    };

    if r.database_id == r.want_db {
        return Ok(());
    }

    if let Some(old_db_id) = r.database_id {
        let old_schema_raw: Option<Value> = sqlx::query_scalar(
            "SELECT schema FROM community.databases WHERE id = $1",
        )
        .bind(old_db_id)
        .fetch_optional(&mut **tx)
        .await?;
        let schema = community_db_schema_of(old_schema_raw.as_ref());
        let vals = r.properties.as_ref().and_then(Value::as_object);
        for p in &schema {
            if let Some(v) = vals.and_then(|m| m.get(&p.key)) {
                if !v.is_null() {
                    let from_txt = display_value(p, Some(v));
                    let prop_event_key = format!("db:{}", p.key);
                    crate::shared_sql::community_insert_property_event(
                        &mut **tx,
                        page_id,
                        &prop_event_key,
                        from_txt.as_deref(),
                        None,
                        by_user_id,
                    )
                    .await?;
                }
            }
        }
    }

    let next_props = if r.want_db.is_some() {
        Some(json!({}))
    } else {
        None
    };
    sqlx::query(
        "UPDATE community.pages SET database_id = $1, properties = $2 WHERE id = $3",
    )
    .bind(r.want_db)
    .bind(next_props)
    .bind(page_id)
    .execute(&mut **tx)
    .await?;

    Ok(())
}

// ─── Views Helpers (views_helpers.php) ───────────────────────────────────────

pub async fn community_dependency_ok<'e, E>(
    ex: E,
    database_id: i64,
    key: &str,
    row_id: Option<Uuid>,
    replacement: Option<&Value>,
) -> Result<bool, sqlx::Error>
where
    E: Executor<'e, Database = Postgres>,
{
    let rep_val = replacement.cloned().unwrap_or_else(|| json!([]));
    let ok: bool = sqlx::query_scalar(
        "WITH RECURSIVE edges AS ( \
           SELECT p.public_id::text AS source, value AS target \
             FROM community.pages p \
             CROSS JOIN LATERAL jsonb_array_elements_text( \
                 CASE WHEN p.public_id = $3 \
                      THEN $4::jsonb \
                      ELSE coalesce(p.properties->$2, '[]'::jsonb) \
                 END \
             ) AS value \
            WHERE p.database_id = $1 AND p.deleted_at IS NULL \
         ), walk AS ( \
           SELECT source AS origin, target, ARRAY[source, target] AS path, source = target AS cycle, 1 AS depth FROM edges \
           UNION ALL \
           SELECT w.origin, e.target, w.path || e.target, e.target = ANY(w.path), w.depth + 1 \
             FROM walk w JOIN edges e ON e.source = w.target WHERE NOT w.cycle AND w.depth < 50 \
         ) SELECT NOT EXISTS(SELECT 1 FROM walk WHERE cycle OR depth >= 50)",
    )
    .bind(database_id)
    .bind(key)
    .bind(row_id)
    .bind(rep_val)
    .fetch_one(ex)
    .await?;
    Ok(ok)
}

#[allow(clippy::too_many_arguments)]
pub async fn community_chart_data(
    pool: &PgPool,
    viewer: &UserRow,
    perms: &[PermissionSpec],
    db_row: &DbRow,
    schema: &[PropDef],
    view: &Value,
    from: &str,
    to: &str,
    owner: &str,
) -> Result<Value, ChartDataError> {
    let filter_parts = compile_filter_parts(view.get("filter"), schema)
        .map_err(|_| ChartDataError::InvalidArg("bad_filter"))?;

    let key = view.get("group_by").and_then(Value::as_str);
    let kind = key.and_then(|k| group_kind(k, schema));

    let mut date_key: Option<&str> = if kind == Some("date") { key } else { None };
    if date_key.is_none() {
        for prop in schema {
            if prop.prop_type == "date" {
                date_key = Some(prop.key.as_str());
                break;
            }
        }
    }

    let person_key: Option<&str> = schema
        .iter()
        .find(|p| p.prop_type == "person")
        .map(|p| p.key.as_str());

    let mut applied = true;
    let mut range_sql: Option<DateRangeSql> = None;
    if !from.is_empty() || !to.is_empty() {
        if let Some(dk) = date_key {
            range_sql = Some(
                date_range(dk, schema, from, to)
                    .map_err(|_| ChartDataError::InvalidArg("bad_date_range"))?,
            );
        } else {
            if clean_day(from).is_none() || clean_day(to).is_none() || from > to {
                return Err(ChartDataError::InvalidArg("bad_date_range"));
            }
            applied = false;
        }
    }

    if !owner.is_empty() && !is_valid_lower_username_token(owner) {
        return Err(ChartDataError::InvalidArg("bad_owner"));
    }

    let agg = view
        .get("aggregate")
        .and_then(Value::as_str)
        .unwrap_or("count");
    let chart_kind = view
        .get("kind")
        .and_then(Value::as_str)
        .unwrap_or("bar");
    let bucket = view
        .get("bucket")
        .and_then(Value::as_str)
        .unwrap_or("month");
    let on_prop = view.get("on_prop").and_then(Value::as_str);

    let mut qb: QueryBuilder<'_, Postgres> = QueryBuilder::new("WITH grouped AS (SELECT ");

    // Label expression
    match (key, kind) {
        (None, _) => {
            qb.push("'전체'::text");
        }
        (Some(_), Some("status")) => {
            qb.push("coalesce(p.status, '미정')");
        }
        (Some(_), Some("owner")) => {
            qb.push("coalesce(owner.username, '미정')");
        }
        (Some(_), Some("verified")) => {
            qb.push("CASE WHEN p.verified_at IS NULL THEN '미검증' WHEN p.verify_expires_at < now() THEN '만료' ELSE '검증됨' END");
        }
        (Some(k), Some("date")) => {
            if k == "due" {
                qb.push("coalesce(to_char(date_trunc(CAST(");
                qb.push_bind(bucket.to_string());
                qb.push(" AS text), p.due_date), 'YYYY-MM-DD'), '미정')");
            } else {
                qb.push("coalesce(to_char(date_trunc(CAST(");
                qb.push_bind(bucket.to_string());
                qb.push(" AS text), CAST(left(p.properties->CAST(");
                qb.push_bind(k.to_string());
                qb.push(" AS text)->>'start', 10) AS date)), 'YYYY-MM-DD'), '미정')");
            }
        }
        (Some(_), Some("multi_select")) => {
            qb.push("coalesce(choice.label, '미정')");
        }
        (Some(k), Some("checkbox")) => {
            qb.push("CASE WHEN p.properties->>CAST(");
            qb.push_bind(k.to_string());
            qb.push(" AS text) = 'true' THEN '체크' ELSE '미체크' END");
        }
        (Some(k), _) => {
            qb.push("coalesce(p.properties->>CAST(");
            qb.push_bind(k.to_string());
            qb.push(" AS text), '미정')");
        }
    }

    qb.push(" AS label, ");

    // count + sum
    if agg == "count" {
        qb.push("count(1::numeric) AS samples, sum(1::numeric) AS total ");
    } else {
        let amt_key = on_prop.unwrap_or("").to_string();
        qb.push("count(CASE WHEN jsonb_typeof(p.properties->CAST(");
        qb.push_bind(amt_key.clone());
        qb.push(" AS text)) = 'number' THEN (p.properties->>CAST(");
        qb.push_bind(amt_key.clone());
        qb.push(" AS text))::numeric END) AS samples, sum(CASE WHEN jsonb_typeof(p.properties->CAST(");
        qb.push_bind(amt_key.clone());
        qb.push(" AS text)) = 'number' THEN (p.properties->>CAST(");
        qb.push_bind(amt_key);
        qb.push(" AS text))::numeric END) AS total ");
    }

    qb.push(
        "FROM community.pages p \
         JOIN community.spaces s ON s.id = p.space_id \
         LEFT JOIN public.users owner ON owner.id = s.owner_user_id \
         LEFT JOIN community.spaces pb ON pb.id = p.published_board_id ",
    );
    push_share_rank_join(&mut qb, effective_share_viewer_id(viewer));
    if let (Some(k), Some("multi_select")) = (key, kind) {
        qb.push(" LEFT JOIN LATERAL jsonb_array_elements_text(coalesce(p.properties->CAST(");
        qb.push_bind(k.to_string());
        qb.push(" AS text), '[]'::jsonb)) AS choice(label) ON TRUE ");
    }

    qb.push(" WHERE (p.database_id = ");
    qb.push_bind(db_row.id);
    qb.push(" OR EXISTS (SELECT 1 FROM community.task_project_placements tp WHERE tp.database_id = ");
    qb.push_bind(db_row.id);
    qb.push(" AND tp.page_id = p.id)) AND p.deleted_at IS NULL AND ");
    community_visible_pages_where(&mut qb, viewer, perms);
    qb.push(" AND (");
    push_filter_sql(&mut qb, &filter_parts);
    qb.push(") AND (");
    if let Some(ref rng) = range_sql {
        push_date_range_sql(&mut qb, rng);
    } else {
        qb.push("TRUE");
    }
    qb.push(") AND (");
    if owner.is_empty() {
        qb.push("TRUE");
    } else if let Some(pk) = person_key {
        qb.push("p.properties->>CAST(");
        qb.push_bind(pk.to_string());
        qb.push(" AS text) = CAST(");
        qb.push_bind(owner.to_string());
        qb.push(" AS text)");
    } else {
        qb.push("owner.username = CAST(");
        qb.push_bind(owner.to_string());
        qb.push(" AS text)");
    }
    qb.push(
        ") GROUP BY 1), \
         ranked AS (SELECT label, samples, total, row_number() OVER (ORDER BY label) AS rank FROM grouped) \
         SELECT CASE WHEN min(rank) > 50 THEN '그 밖' ELSE min(label) END AS label, \
                sum(samples)::bigint AS samples, \
                sum(total)::double precision AS total \
           FROM ranked \
          GROUP BY CASE WHEN rank > 50 THEN 0 ELSE rank END \
          ORDER BY min(rank)",
    );

    #[derive(FromRow)]
    struct ChartRow {
        label: String,
        samples: Option<i64>,
        total: Option<f64>,
    }

    let rows = qb
        .build_query_as::<ChartRow>()
        .fetch_all(pool)
        .await
        .map_err(ChartDataError::Db)?;

    let mut groups = Vec::with_capacity(rows.len());
    for r in rows {
        let samples = r.samples.unwrap_or(0);
        let value = match agg {
            "count" => json!(samples),
            "avg" => {
                if samples == 0 {
                    Value::Null
                } else {
                    r.total.map(|t| json!(t / (samples as f64))).unwrap_or(Value::Null)
                }
            }
            _ => r.total.map(|t| json!(t)).unwrap_or(Value::Null),
        };
        groups.push(json!({ "label": r.label, "value": value }));
    }
    if key.is_none() && groups.is_empty() {
        groups.push(json!({
            "label": "전체",
            "value": if agg == "count" { json!(0) } else { Value::Null }
        }));
    }

    Ok(json!({
        "chart": {
            "kind": chart_kind,
            "aggregate": agg,
            "groups": groups,
        },
        "filter_applied": applied,
    }))
}

pub async fn community_db_widget_context(
    pool: &PgPool,
    doc_val: &Value,
    viewer: &UserRow,
    perms: &[PermissionSpec],
) -> Result<Map<String, Value>, sqlx::Error> {
    let mut out = Map::new();
    let Some(blocks) = doc_val.get("blocks").and_then(Value::as_array) else {
        return Ok(out);
    };
    let mut stack: Vec<&Value> = blocks.iter().rev().collect();
    let auth_u = to_auth_user_from_row(viewer);

    while let Some(block) = stack.pop() {
        let Some(obj) = block.as_object() else {
            continue;
        };
        if obj.get("type").and_then(Value::as_str) == Some("db_view") {
            let id = obj.get("id").and_then(Value::as_str).unwrap_or("").to_string();
            out.insert(id.clone(), Value::Null);
            if let Some(db_uuid) = obj
                .get("database_id")
                .and_then(Value::as_str)
                .and_then(|s| Uuid::parse_str(s).ok())
            {
                if let Some(db_row) = community_db_row(pool, db_uuid).await? {
                    if let Some(page) =
                        community_page_row_nodoc(pool, db_row.page_public_id, viewer).await?
                    {
                        let auth_p = to_auth_page_row(&page);
                        if decide_page_read(&auth_u, &auth_p, perms).0 {
                            let schema = community_db_schema_of(Some(&db_row.schema));
                            let views = community_db_views_of(Some(&db_row.views), &schema);
                            let wanted_vid = obj.get("view_id").and_then(Value::as_str);
                            for view in views {
                                if view.get("id").and_then(Value::as_str) == wanted_vid
                                    && view.get("type").and_then(Value::as_str) != Some("form")
                                {
                                    out.insert(
                                        id.clone(),
                                        json!({
                                            "title": page.title,
                                            "name": view.get("name").cloned().unwrap_or(Value::Null),
                                            "type": view.get("type").cloned().unwrap_or(Value::Null),
                                            "view": view,
                                            "schema": schema,
                                        }),
                                    );
                                    break;
                                }
                            }
                        }
                    }
                }
            }
        }
        if let Some(children) = obj.get("children").and_then(Value::as_array) {
            for ch in children.iter().rev() {
                stack.push(ch);
            }
        }
    }
    Ok(out)
}

// ─── Forms Helpers (forms_helpers.php) ───────────────────────────────────────

pub async fn community_form_public_allowed(
    pool: &PgPool,
    page: &PageRow,
    actor: &UserRow,
) -> Result<bool, sqlx::Error> {
    let auth_u = to_auth_user_from_row(actor);
    let auth_p = to_auth_page_row(page);
    if !decide_web_publish(&auth_u, &auth_p).0 {
        return Ok(false);
    }
    let has_pub: bool = sqlx::query_scalar(
        "SELECT EXISTS( \
           SELECT 1 FROM community.web_publications \
            WHERE page_id = $1 AND revoked_at IS NULL \
              AND (expires_at IS NULL OR expires_at > now()) \
         )",
    )
    .bind(page.id)
    .fetch_one(pool)
    .await?;
    Ok(has_pub)
}

pub fn community_form_values(
    view: &Value,
    schema: &[PropDef],
    values: &Value,
) -> Result<(String, Map<String, Value>), &'static str> {
    let questions = view
        .get("questions")
        .and_then(Value::as_array)
        .ok_or("bad_question")?;
    let val_map = values.as_object().ok_or("unknown_prop")?;

    let mut q_props = HashSet::with_capacity(questions.len());
    for q in questions {
        if let Some(p) = q.get("prop").and_then(Value::as_str) {
            q_props.insert(p);
        }
    }
    for k in val_map.keys() {
        if !q_props.contains(k.as_str()) {
            return Err("unknown_prop");
        }
    }

    let mut clean = Map::new();
    let mut title: Option<String> = None;

    for q in questions {
        let key = q.get("prop").and_then(Value::as_str).ok_or("bad_question")?;
        let required = q.get("required").and_then(Value::as_bool).unwrap_or(false);
        if let Some(cond) = q.get("show_if").and_then(Value::as_object) {
            let cond_prop = cond.get("prop").and_then(Value::as_str).unwrap_or("");
            let cond_eq = cond.get("equals");
            if clean.get(cond_prop) != cond_eq {
                continue;
            }
        }
        let prop = if key == "title" {
            PropDef {
                key: "title".to_string(),
                name: "제목".to_string(),
                prop_type: "text".to_string(),
                options: None,
                option_labels: None,
                target: None,
                depends: None,
            }
        } else {
            find_prop(schema, key).ok_or("bad_question")?.clone()
        };
        if !FORM_TYPES.contains(&prop.prop_type.as_str()) {
            return Err("bad_question");
        }
        let raw_v = val_map.get(key).unwrap_or(&Value::Null);
        let Ok(cleaned) = clean_value(&prop, raw_v) else {
            return Err("bad_value");
        };
        if required && cleaned.is_none() {
            return Err("bad_value");
        }
        let Some(answer) = cleaned else {
            continue;
        };
        if key == "title" {
            let s = answer.as_str().ok_or("bad_title")?;
            let trimmed = s.trim();
            if trimmed.chars().count() > 200 || s.chars().any(is_unicode_c) {
                return Err("bad_title");
            }
            title = Some(trimmed.to_string());
        } else {
            clean.insert(key.to_string(), answer);
        }
    }

    let final_title = title.unwrap_or_else(|| format!("응답 – {}", seoul_now_hm()));
    Ok((final_title, clean))
}

pub fn community_form_public_definition(view: &Value, schema: &[PropDef]) -> Value {
    let mut out_qs = Vec::new();
    if let Some(qs) = view.get("questions").and_then(Value::as_array) {
        for q in qs {
            let Some(mut qobj) = q.as_object().cloned() else {
                continue;
            };
            let key = qobj.get("prop").and_then(Value::as_str).unwrap_or("");
            if key == "title" {
                qobj.insert("name".to_string(), Value::String("제목".to_string()));
                qobj.insert("type".to_string(), Value::String("text".to_string()));
                qobj.insert("options".to_string(), Value::Array(Vec::new()));
            } else if let Some(p) = find_prop(schema, key) {
                qobj.insert("name".to_string(), Value::String(p.name.clone()));
                qobj.insert("type".to_string(), Value::String(p.prop_type.clone()));
                let opts = p
                    .options
                    .as_ref()
                    .map(|o| o.iter().cloned().map(Value::String).collect())
                    .unwrap_or_default();
                qobj.insert("options".to_string(), Value::Array(opts));
            }
            out_qs.push(Value::Object(qobj));
        }
    }
    json!({
        "id": view.get("id").cloned().unwrap_or(Value::Null),
        "name": view.get("name").cloned().unwrap_or(Value::Null),
        "intro": view.get("intro").cloned().unwrap_or_else(|| Value::String(String::new())),
        "anonymous": view.get("anonymous").cloned().unwrap_or(Value::Bool(false)),
        "questions": out_qs,
    })
}

pub async fn community_form_identity_hidden(
    pool: &PgPool,
    viewer: &UserRow,
    row: &PageRow,
) -> Result<bool, sqlx::Error> {
    if row.form_anonymous != Some(true) {
        return Ok(false);
    }
    let Some(db_page_pid) = row.db_row_page_public_id else {
        return Ok(true);
    };
    let Some(db_page) = community_page_row_nodoc(pool, db_page_pid, viewer).await? else {
        return Ok(true);
    };
    let auth_u = to_auth_user_from_row(viewer);
    let auth_db_page = to_auth_page_row(&db_page);
    Ok(!can_see_form_identity(&auth_u, &auth_db_page))
}

pub fn community_form_redact_metadata(payload: Value) -> Value {
    match payload {
        Value::Object(mut map) => {
            let keys: Vec<String> = map.keys().cloned().collect();
            for key in keys {
                if matches!(
                    key.as_str(),
                    "by" | "by_display_name"
                        | "author"
                        | "author_id"
                        | "author_name"
                        | "author_display_name"
                        | "last_edited_by"
                        | "last_edited_by_name"
                        | "last_edited_by_display_name"
                        | "writer"
                        | "accepted_by"
                        | "decided_by"
                        | "actor"
                        | "actor_id"
                        | "actor_name"
                        | "actor_display_name"
                        | "editors"
                ) {
                    let replacement = match key.as_str() {
                        "editors" => json!([]),
                        "by" => json!("익명 응답"),
                        _ => Value::Null,
                    };
                    map.insert(key, replacement);
                } else if !matches!(
                    key.as_str(),
                    "doc" | "values" | "properties" | "mention_labels"
                ) {
                    if let Some(v) = map.remove(&key) {
                        map.insert(key, community_form_redact_metadata(v));
                    }
                }
            }
            Value::Object(map)
        }
        Value::Array(arr) => {
            Value::Array(arr.into_iter().map(community_form_redact_metadata).collect())
        }
        other => other,
    }
}

pub async fn community_form_response_identity(
    pool: &PgPool,
    viewer: &UserRow,
    row: &PageRow,
) -> Result<Option<Value>, sqlx::Error> {
    if row.form_view_id.is_none() {
        return Ok(None);
    }
    if row.public_form_response {
        return Ok(Some(json!({
            "anonymous": true,
            "hidden": true,
            "username": Value::Null,
            "display_name": "공개 응답",
        })));
    }
    let hidden = community_form_identity_hidden(pool, viewer, row).await?;
    Ok(Some(json!({
        "anonymous": row.form_anonymous == Some(true),
        "hidden": hidden,
        "username": if hidden { Value::Null } else { json!(row.author_username) },
        "display_name": if hidden { json!("익명 응답") } else { json!(row.author_display_name) },
    })))
}

#[derive(Debug, Clone)]
pub struct FormCreateResponseOutcome {
    pub page_id: i64,
    pub page_public_id: Uuid,
    pub block_count: usize,
    pub self_shared: bool,
    pub response_json: Value,
}

#[allow(clippy::too_many_arguments)]
pub async fn community_form_create_response(
    tx: &mut Transaction<'_, Postgres>,
    db_row: &DbRow,
    db_page: &PageRow,
    view: &Value,
    clean_title: &str,
    clean_props: &Map<String, Value>,
    actor: Option<&UserRow>,
) -> Result<FormCreateResponseOutcome, FormSubmitError> {
    if community_db_row_count(&mut **tx, db_row.id).await? >= MAX_ROWS {
        return Err(FormSubmitError::TooManyRows);
    }

    let view_id = view.get("id").and_then(Value::as_str).unwrap_or("");
    let anonymous = view
        .get("anonymous")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let notify = view.get("notify").and_then(Value::as_bool).unwrap_or(true);
    let actor_id = actor.map(|u| u.id);

    #[derive(FromRow)]
    struct RateRow {
        personal: Option<i64>,
        daily: Option<i64>,
    }
    let rate = sqlx::query_as::<_, RateRow>(
        "SELECT count(*) FILTER (WHERE author_id = $1 AND created_at > now() - interval '1 hour')::bigint AS personal, \
                count(*) FILTER (WHERE created_at >= date_trunc('day', now() AT TIME ZONE 'Asia/Seoul') AT TIME ZONE 'Asia/Seoul')::bigint AS daily \
           FROM community.pages \
          WHERE database_id = $2 AND form_view_id = $3",
    )
    .bind(actor_id)
    .bind(db_row.id)
    .bind(view_id)
    .fetch_one(&mut **tx)
    .await?;

    if rate.personal.unwrap_or(0) >= FORM_HOURLY_PER_USER_LIMIT
        || rate.daily.unwrap_or(0) >= FORM_DAILY_LIMIT
    {
        return Err(FormSubmitError::RateLimit);
    }

    let empty_para = json!({
        "schema": 1,
        "blocks": [{ "id": doc::uuid4(), "type": "paragraph", "text": [] }]
    });
    let extracted = crate::shared_sql::doc::extract_doc(&empty_para);
    let (tsv_input, _) = moa_core::search_text::index_text(&[clean_title, &extracted.plain_text]);
    let pos = community_next_position(&mut **tx, db_page.space_id, Some(db_page.id)).await?;
    let public_id = Uuid::new_v4();

    let created_id: i64 = sqlx::query_scalar(
        "INSERT INTO community.pages \
         (public_id, status, space_id, parent_page_id, title, doc, doc_version, plain_text, search_tsv, \
          block_count, author_id, last_edited_by, visibility, position, database_id, properties, icon, \
          form_view_id, form_anonymous, public_form_response) \
         VALUES ($1, NULL, $2, $3, $4, $5, 1, $6, strip(to_tsvector('simple', $7)), \
                 $8, $9, $9, 'private', $10, $11, $12, NULL, $13, $14, $15) \
         RETURNING id",
    )
    .bind(public_id)
    .bind(db_page.space_id)
    .bind(db_page.id)
    .bind(clean_title)
    .bind(&empty_para)
    .bind(&extracted.plain_text)
    .bind(&tsv_input)
    .bind(extracted.block_count as i32)
    .bind(actor_id)
    .bind(pos)
    .bind(db_row.id)
    .bind(Value::Object(clean_props.clone()))
    .bind(view_id)
    .bind(anonymous)
    .bind(actor.is_none())
    .fetch_one(&mut **tx)
    .await?;

    community_rewrite_derived(
        tx,
        created_id,
        &extracted.block_rows,
        &extracted.link_refs,
    )
    .await?;

    let mut self_shared = false;
    let mut can_read = false;

    if let Some(u) = actor {
        if let Some(page) =
            community_page_row_by_id(&mut **tx, created_id, u, false, false, false).await?
        {
            let already_reads = community_authz::decide_page_read(u, &page).0;
            if !anonymous && !already_reads {
                sqlx::query(
                    "INSERT INTO community.page_shares (page_id, user_id, level, granted_by) \
                     VALUES ($1, $2, 'view', $2) \
                     ON CONFLICT (page_id, user_id) DO NOTHING",
                )
                .bind(created_id)
                .bind(u.id)
                .execute(&mut **tx)
                .await?;
                self_shared = true;
            }
            can_read = !anonymous && (self_shared || already_reads);
        }
    }

    if notify {
        let recipient = if db_page.space_kind == "personal" {
            db_page.space_owner_user_id
        } else {
            db_page.author_id
        };
        if let Some(rec_id) = recipient {
            if rec_id > 0 && Some(rec_id) != actor_id {
                if let Some(rec_user) = community_user_by_id(&mut **tx, rec_id).await? {
                    if rec_user.is_active && can_community_write(&rec_user.role) {
                        if let Some(rec_page) =
                            community_page_row_by_id(&mut **tx, created_id, &rec_user, false, false, false)
                                .await?
                        {
                            let perms = load_user_permissions_tx(&mut **tx, &rec_user.role).await?;
                            let auth_rec = to_auth_user_from_row(&rec_user);
                            let auth_page = to_auth_page_row(&rec_page);
                            if decide_mention_target(Some(&auth_rec), &auth_page, &perms).0 {
                                sqlx::query(
                                    "INSERT INTO community.notifications (user_id, kind, page_id, comment_id, actor_id) \
                                     VALUES ($1, 'form_response', $2, NULL, $3)",
                                )
                                .bind(rec_id)
                                .bind(created_id)
                                .bind(actor_id)
                                .execute(&mut **tx)
                                .await?;
                            }
                        }
                    }
                }
            }
        }
    }

    let response_json = json!({
        "received": true,
        "page_id": if can_read { json!(public_id.to_string()) } else { Value::Null },
        "url": if can_read { json!(format!("/community/p/{public_id}")) } else { Value::Null },
    });

    Ok(FormCreateResponseOutcome {
        page_id: created_id,
        page_public_id: public_id,
        block_count: extracted.block_count,
        self_shared,
        response_json,
    })
}

async fn load_user_permissions_tx<'e, E>(
    ex: E,
    role: &str,
) -> Result<Vec<PermissionSpec>, sqlx::Error>
where
    E: Executor<'e, Database = Postgres>,
{
    #[derive(FromRow)]
    struct Row {
        access_level: String,
        can_read: bool,
        can_upload: bool,
    }
    let rows = sqlx::query_as::<_, Row>(
        "SELECT access_level, can_read, can_upload FROM public.permissions WHERE role = $1",
    )
    .bind(role)
    .fetch_all(ex)
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| PermissionSpec {
            access_level: r.access_level,
            can_read: r.can_read,
            can_upload: r.can_upload,
        })
        .collect())
}

// ─── Integration Helpers for pages_create / pages_get ────────────────────────

/// Validates and cleans incoming `properties` for a new database row in `pages_create`.
/// Mirrors `pages_create.php` lines 488-534.
pub async fn prepare_row_properties_for_create(
    pool: &PgPool,
    db_row: &DbRow,
    parent_row: &PageRow,
    raw_props: Option<&Value>,
    template_props: Option<&Value>,
    actor: &UserRow,
    perms: &[PermissionSpec],
) -> Result<Map<String, Value>, (StatusCode, &'static str, String)> {
    let schema = community_db_schema_of(Some(&db_row.schema));
    let mut merged = Map::new();

    if let Some(tp) = template_props.and_then(Value::as_object) {
        for p in &schema {
            if matches!(
                p.prop_type.as_str(),
                "text" | "number" | "checkbox" | "url" | "email" | "phone" | "date" | "select" | "multi_select"
            ) {
                if let Some(v) = tp.get(&p.key) {
                    if let Ok(Some(clean)) = clean_value(p, v) {
                        merged.insert(p.key.clone(), clean);
                    }
                }
            }
        }
    }

    if let Some(rp_val) = raw_props {
        let rp = rp_val.as_object().ok_or((
            StatusCode::BAD_REQUEST,
            "bad_request",
            "요청이 올바르지 않습니다".to_string(),
        ))?;
        if rp.len() > MAX_PROPS {
            return Err((
                StatusCode::BAD_REQUEST,
                "bad_request",
                "요청이 올바르지 않습니다".to_string(),
            ));
        }
        for (k, v) in rp {
            merged.insert(k.clone(), v.clone());
        }
    }

    let mut clean_out = Map::new();
    for (k, v) in &merged {
        let Some(prop) = find_prop(&schema, k) else {
            return Err((
                StatusCode::BAD_REQUEST,
                "unknown_prop",
                "없는 속성입니다".to_string(),
            ));
        };
        let Ok(clean_opt) = clean_value(prop, v) else {
            return Err((
                StatusCode::BAD_REQUEST,
                "bad_value",
                format!("「{}」 값의 모양이 맞지 않습니다", prop.name),
            ));
        };
        if let Some(clean_val) = clean_opt {
            if prop.prop_type == "person" {
                let uname = clean_val.as_str().unwrap_or("");
                let ok = community_db_person_ok(pool, uname, parent_row.public_id)
                    .await
                    .unwrap_or(false);
                if !ok {
                    return Err((
                        StatusCode::BAD_REQUEST,
                        "person_not_permitted",
                        "이 데이터베이스를 볼 수 없는 사람은 넣을 수 없습니다".to_string(),
                    ));
                }
            }
            if matches!(prop.prop_type.as_str(), "relation" | "file") {
                let ok = community_db_refs_ok(
                    pool,
                    prop,
                    &clean_val,
                    None,
                    parent_row,
                    actor,
                    perms,
                )
                .await
                .unwrap_or(false);
                if !ok {
                    return Err((
                        StatusCode::BAD_REQUEST,
                        "bad_ref",
                        "넣을 수 없는 행이나 파일이 있습니다".to_string(),
                    ));
                }
            }
            clean_out.insert(k.clone(), clean_val);
        }
    }

    let row_cnt = community_db_row_count(pool, db_row.id)
        .await
        .unwrap_or(MAX_ROWS);
    if row_cnt >= MAX_ROWS {
        return Err((
            StatusCode::BAD_REQUEST,
            "too_many_rows",
            format!("한 데이터베이스에는 행을 {MAX_ROWS}개까지 둡니다"),
        ));
    }

    Ok(clean_out)
}

/// Inserts a `community.databases` row inside an active transaction for `pages_create {database: true}`.
pub async fn create_database_in_tx(
    tx: &mut Transaction<'_, Postgres>,
    page_id: i64,
    actor_id: i64,
    preset_project: bool,
    project_color: Option<&str>,
) -> Result<(Uuid, Option<String>, Option<String>), sqlx::Error> {
    if preset_project {
        let shape = project_preset(&[], &[]).expect("project preset constants must validate");
        let schema_val = serde_json::to_value(&shape.schema).unwrap_or_else(|_| json!([]));
        let views_val = Value::Array(shape.views);
        let pub_id: Uuid = sqlx::query_scalar(
            "INSERT INTO community.databases (page_id, schema, views, created_by, purpose, color) \
             VALUES ($1, $2, $3, $4, 'project', $5) \
             RETURNING public_id",
        )
        .bind(page_id)
        .bind(schema_val)
        .bind(views_val)
        .bind(actor_id)
        .bind(project_color)
        .fetch_one(&mut **tx)
        .await?;
        Ok((
            pub_id,
            Some("project".to_string()),
            project_color.map(str::to_string),
        ))
    } else {
        let pub_id: Uuid = sqlx::query_scalar(
            "INSERT INTO community.databases (page_id, schema, created_by) \
             VALUES ($1, '[]'::jsonb, $2) \
             RETURNING public_id",
        )
        .bind(page_id)
        .bind(actor_id)
        .fetch_one(&mut **tx)
        .await?;
        Ok((pub_id, None, None))
    }
}

/// Parses RFC3339 or PostgreSQL timestamp strings to compare optimistic version tokens.
pub fn version_matches(provided: &str, db_updated_at: chrono::DateTime<Utc>) -> bool {
    if provided == format_db_version(db_updated_at) {
        return true;
    }
    let target = db_updated_at.timestamp_micros();
    if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(provided) {
        return dt.with_timezone(&Utc).timestamp_micros() == target;
    }
    for fmt in [
        "%Y-%m-%d %H:%M:%S%.f%#z",
        "%Y-%m-%d %H:%M:%S%#z",
        "%Y-%m-%d %H:%M:%S%.f%:z",
        "%Y-%m-%d %H:%M:%S%:z",
    ] {
        if let Ok(dt) = chrono::DateTime::parse_from_str(provided, fmt) {
            return dt.with_timezone(&Utc).timestamp_micros() == target;
        }
    }
    if let Ok(ndt) = NaiveDateTime::parse_from_str(provided, "%Y-%m-%d %H:%M:%S%.f") {
        return ndt.and_utc().timestamp_micros() == target;
    }
    false
}

/// Ensures `SpaceRow` has a valid `kind` check helper if needed by callers.
pub fn is_personal_space(space: &SpaceRow) -> bool {
    space.kind == "personal"
}

// ─── Comprehensive Unit Tests ────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_schema() -> Vec<PropDef> {
        vec![
            PropDef {
                key: "p11111111".into(),
                name: "메모".into(),
                prop_type: "text".into(),
                options: None,
                option_labels: None,
                target: None,
                depends: None,
            },
            PropDef {
                key: "p22222222".into(),
                name: "금액".into(),
                prop_type: "number".into(),
                options: None,
                option_labels: None,
                target: None,
                depends: None,
            },
            PropDef {
                key: "p33333333".into(),
                name: "완료".into(),
                prop_type: "checkbox".into(),
                options: None,
                option_labels: None,
                target: None,
                depends: None,
            },
            PropDef {
                key: "p44444444".into(),
                name: "분류".into(),
                prop_type: "select".into(),
                options: Some(vec!["기획".into(), "개발".into(), "QA".into()]),
                option_labels: None,
                target: None,
                depends: None,
            },
            PropDef {
                key: "p55555555".into(),
                name: "태그".into(),
                prop_type: "multi_select".into(),
                options: Some(vec!["긴급".into(), "백엔드".into()]),
                option_labels: None,
                target: None,
                depends: None,
            },
            PropDef {
                key: "p66666666".into(),
                name: "일정".into(),
                prop_type: "date".into(),
                options: None,
                option_labels: None,
                target: None,
                depends: None,
            },
            PropDef {
                key: "p77777777".into(),
                name: "홈페이지".into(),
                prop_type: "url".into(),
                options: None,
                option_labels: None,
                target: None,
                depends: None,
            },
            PropDef {
                key: "p88888888".into(),
                name: "이메일".into(),
                prop_type: "email".into(),
                options: None,
                option_labels: None,
                target: None,
                depends: None,
            },
            PropDef {
                key: "p99999999".into(),
                name: "연락처".into(),
                prop_type: "phone".into(),
                options: None,
                option_labels: None,
                target: None,
                depends: None,
            },
            PropDef {
                key: "paaaaaaaa".into(),
                name: "담당".into(),
                prop_type: "person".into(),
                options: None,
                option_labels: None,
                target: None,
                depends: None,
            },
            PropDef {
                key: "pbbbbbbbb".into(),
                name: "선행".into(),
                prop_type: "relation".into(),
                options: None,
                option_labels: None,
                target: Some("00000000-0000-4000-8000-000000000001".into()),
                depends: Some(true),
            },
            PropDef {
                key: "pcccccccc".into(),
                name: "첨부".into(),
                prop_type: "file".into(),
                options: None,
                option_labels: None,
                target: None,
                depends: None,
            },
        ]
    }

    #[test]
    fn keys_names_and_options_validation() {
        let k = new_key();
        assert!(is_prop_key(&k));
        assert!(is_prop_key(SECTION_KEY));
        assert!(!is_prop_key("badkey"));
        assert!(!is_prop_key("p1234"));

        let vid = new_view_id();
        assert!(is_view_id(&vid));
        assert!(!is_view_id("v123"));

        assert_eq!(clean_name(&json!("  속성1  ")), Some("속성1".to_string()));
        assert_eq!(clean_name(&json!("   ")), None);
        assert_eq!(clean_name(&json!("bad\x07name")), None);
        assert_eq!(clean_name(&json!("a".repeat(51))), None);

        let schema = sample_schema();
        assert!(!name_free(&schema, "제목", None));
        assert!(!name_free(&schema, "메모", None));
        assert!(name_free(&schema, "메모", Some("p11111111")));
        assert!(name_free(&schema, "새속성", None));

        assert!(clean_options(&json!(["A", "a"]), false).is_none());
        assert!(clean_options(&json!([]), false).is_none());
        assert_eq!(clean_options(&json!([]), true), Some(vec![]));
        assert_eq!(
            clean_options(&json!(["  하나 ", "둘"]), false),
            Some(vec!["하나".to_string(), "둘".to_string()])
        );
    }

    #[test]
    fn clean_value_handles_all_property_types() {
        let schema = sample_schema();

        // text
        let txt = find_prop(&schema, "p11111111").unwrap();
        assert_eq!(clean_value(txt, &json!("  ")), Ok(None));
        assert_eq!(clean_value(txt, &json!("안녕\n세계")), Ok(Some(json!("안녕\n세계"))));
        assert_eq!(clean_value(txt, &json!("tab\tbad")), Err(()));

        // number
        let num = find_prop(&schema, "p22222222").unwrap();
        assert_eq!(clean_value(num, &json!(42)), Ok(Some(json!(42))));
        assert_eq!(clean_value(num, &json!("42")), Err(()));
        assert_eq!(clean_value(num, &json!(1e16)), Err(()));

        // checkbox
        let chk = find_prop(&schema, "p33333333").unwrap();
        assert_eq!(clean_value(chk, &json!(true)), Ok(Some(json!(true))));
        assert_eq!(clean_value(chk, &json!("true")), Err(()));

        // select & multi_select
        let sel = find_prop(&schema, "p44444444").unwrap();
        assert_eq!(clean_value(sel, &json!("개발")), Ok(Some(json!("개발"))));
        assert_eq!(clean_value(sel, &json!("없는값")), Err(()));

        let ms = find_prop(&schema, "p55555555").unwrap();
        assert_eq!(clean_value(ms, &json!([])), Ok(None));
        assert_eq!(clean_value(ms, &json!(["긴급", "긴급"])), Err(()));
        assert_eq!(clean_value(ms, &json!(["긴급"])), Ok(Some(json!(["긴급"]))));

        // date
        let dt = find_prop(&schema, "p66666666").unwrap();
        assert_eq!(
            clean_value(dt, &json!({"start": "2026-10-01", "end": "2026-10-05"})),
            Ok(Some(json!({"start": "2026-10-01", "end": "2026-10-05"})))
        );
        assert_eq!(
            clean_value(dt, &json!({"start": "2026-10-05", "end": "2026-10-01"})),
            Err(())
        );
        assert_eq!(
            clean_value(dt, &json!({"start": "2026-02-30"})),
            Err(())
        );
        assert_eq!(
            clean_value(dt, &json!({"start": "2026-10-01T09:30", "end": null})),
            Ok(Some(json!({"start": "2026-10-01T09:30"})))
        );

        // url, email, phone
        let url_p = find_prop(&schema, "p77777777").unwrap();
        assert_eq!(
            clean_value(url_p, &json!("https://example.com/a?b=1")),
            Ok(Some(json!("https://example.com/a?b=1")))
        );
        assert_eq!(clean_value(url_p, &json!("javascript:alert(1)")), Err(()));

        let em_p = find_prop(&schema, "p88888888").unwrap();
        assert_eq!(
            clean_value(em_p, &json!("user@example.com")),
            Ok(Some(json!("user@example.com")))
        );
        assert_eq!(clean_value(em_p, &json!("not-an-email")), Err(()));

        let ph_p = find_prop(&schema, "p99999999").unwrap();
        assert_eq!(
            clean_value(ph_p, &json!("010-1234-5678")),
            Ok(Some(json!("010-1234-5678")))
        );
        assert_eq!(clean_value(ph_p, &json!("---")), Err(()));

        // person, relation, file
        let per = find_prop(&schema, "paaaaaaaa").unwrap();
        assert_eq!(clean_value(per, &json!("alice_1")), Ok(Some(json!("alice_1"))));
        assert_eq!(clean_value(per, &json!("bad user!")), Err(()));

        let rel = find_prop(&schema, "pbbbbbbbb").unwrap();
        assert_eq!(
            clean_value(rel, &json!(["00000000-0000-4000-8000-000000000002"])),
            Ok(Some(json!(["00000000-0000-4000-8000-000000000002"])))
        );
        assert_eq!(clean_value(rel, &json!(["bad-uuid"])), Err(()));

        let fl = find_prop(&schema, "pcccccccc").unwrap();
        assert_eq!(
            clean_value(fl, &json!(["tbox:00000000-0000-4000-8000-000000000003"])),
            Ok(Some(json!(["tbox:00000000-0000-4000-8000-000000000003"])))
        );
        assert_eq!(clean_value(fl, &json!(["att:00000000-0000-4000-8000-000000000003"])), Err(()));
    }

    #[test]
    fn filter_and_sort_compilation_allowlist() {
        let schema = sample_schema();

        let f = json!({
            "and": [
                { "prop": "p11111111", "op": "contains", "value": "보고서" },
                { "prop": "p22222222", "op": "ge", "value": 100 },
                { "prop": "status", "op": "ne", "value": "done" },
                { "prop": "assignee", "op": "eq", "value": "kim" },
                { "prop": "due", "op": "empty" }
            ]
        });
        let parts = compile_filter_parts(Some(&f), &schema).unwrap();
        assert_eq!(parts.len(), 5);
        assert_eq!(parts[0].key_bind.as_deref(), Some("p11111111"));
        assert_eq!(parts[0].val_bind.as_deref(), Some("보고서"));
        assert_eq!(parts[2].val_bind.as_deref(), Some("done"));
        assert!(parts[4].val_bind.is_none());

        // Reject SQL injection attempts & unknown ops/props
        assert!(compile_filter_parts(Some(&json!({"and": [{"prop": "p11111111; DROP TABLE pages", "op": "eq", "value": "x"}]})), &schema).is_err());
        assert!(compile_filter_parts(Some(&json!({"and": [{"prop": "p11111111", "op": "gt", "value": "x"}]})), &schema).is_err());
        assert!(compile_filter_parts(Some(&json!({"or": []})), &schema).is_err());

        // Sort
        let s = json!([
            { "prop": "p22222222", "dir": "desc" },
            { "prop": "due", "dir": "asc" }
        ]);
        let sp = compile_sort_parts(Some(&s), &schema).unwrap();
        assert_eq!(sp.len(), 2);
        assert!(sp[0].desc);
        assert!(!sp[1].desc);
        assert!(compile_sort_parts(Some(&json!([{"prop": "pbbbbbbbb", "dir": "asc"}])), &schema).is_err());
    }

    #[test]
    fn project_preset_is_idempotent_and_clean_view_validates() {
        let p1 = project_preset(&[], &[]).unwrap();
        assert!(p1.added_prop);
        assert_eq!(p1.added_views.len(), 4);
        assert_eq!(p1.schema.len(), 1);
        assert_eq!(p1.views.len(), 4);

        // Second invocation adds nothing
        let p2 = project_preset(&p1.schema, &p1.views).unwrap();
        assert!(!p2.added_prop);
        assert!(p2.added_views.is_empty());
        assert_eq!(p2.views.len(), 4);

        // Form view with show_if
        let schema = sample_schema();
        let form_raw = json!({
            "name": "문의 양식",
            "type": "form",
            "intro": "내용을 적어 주세요",
            "audience": "internal",
            "anonymous": true,
            "open": true,
            "questions": [
                { "prop": "title", "required": true },
                { "prop": "p44444444", "required": true },
                { "prop": "p11111111", "required": false, "show_if": { "prop": "p44444444", "equals": "개발" } }
            ]
        });
        let cleaned = clean_view(&form_raw, &schema).unwrap();
        assert_eq!(cleaned.get("notify").and_then(Value::as_bool), Some(true));
        assert_eq!(cleaned.get("public").and_then(Value::as_bool), Some(false));

        // Chained show_if is forbidden
        let chained = json!({
            "name": "체이닝",
            "type": "form",
            "questions": [
                { "prop": "p33333333", "required": false },
                { "prop": "p44444444", "required": false, "show_if": { "prop": "p33333333", "equals": true } },
                { "prop": "p11111111", "required": false, "show_if": { "prop": "p44444444", "equals": "개발" } }
            ]
        });
        assert!(clean_view(&chained, &schema).is_none());
    }

    #[test]
    fn form_values_and_redaction_and_summary_compile() {
        let schema = sample_schema();
        let view = json!({
            "id": "v12345678",
            "name": "설문",
            "type": "form",
            "questions": [
                { "prop": "title", "required": false },
                { "prop": "p44444444", "required": true },
                { "prop": "p11111111", "required": true, "show_if": { "prop": "p44444444", "equals": "개발" } }
            ]
        });

        // When show_if condition does NOT match ("기획" != "개발"), required p11111111 is skipped and discarded
        let (t1, props1) = community_form_values(
            &view,
            &schema,
            &json!({ "p44444444": "기획", "p11111111": "숨겨진 입력" }),
        )
        .unwrap();
        assert!(t1.starts_with("응답 – "));
        assert_eq!(props1.get("p44444444"), Some(&json!("기획")));
        assert!(!props1.contains_key("p11111111"));

        // When condition matches ("개발"), p11111111 is required
        assert!(community_form_values(&view, &schema, &json!({ "p44444444": "개발" })).is_err());

        // Redact metadata leaves doc/values/properties untouched
        let redacted = community_form_redact_metadata(json!({
            "author_name": "secret",
            "by": "secret",
            "editors": ["a"],
            "values": { "author_name": "keep_user_val" },
            "nested": { "actor_display_name": "secret_display" }
        }));
        assert_eq!(redacted["author_name"], Value::Null);
        assert_eq!(redacted["by"], json!("익명 응답"));
        assert_eq!(redacted["editors"], json!([]));
        assert_eq!(redacted["values"]["author_name"], json!("keep_user_val"));
        assert_eq!(redacted["nested"]["actor_display_name"], Value::Null);

        // Compile summary & date range
        let sum = compile_summary(&schema);
        assert!(sum.needs_today);
        assert!(!sum.select_sql.is_empty());
        assert!(date_range("due", &schema, "2026-01-01", "2026-01-31").is_ok());
        assert!(date_range("due", &schema, "2026-01-01", "2028-01-01").is_err());
    }

    #[test]
    fn duplicate_view_types_keep_independent_configs() {
        let schema = sample_schema();
        let view_a = clean_view(
            &json!({
                "name": "전체 업무",
                "type": "list",
                "group_by": "status",
                "is_default": true,
                "visible_cols": ["due", "assignee", "p11111111"],
                "collapsed_subtasks": false,
                "filter": { "and": [{ "prop": "status", "op": "ne", "value": "done" }] },
                "sort": [{ "prop": "due", "dir": "asc" }]
            }),
            &schema,
        )
        .expect("list view A should clean");
        let view_b = clean_view(
            &json!({
                "name": "마감일 순",
                "type": "list",
                "group_by": "assignee",
                "is_default": false,
                "visible_cols": ["status", "p44444444"],
                "collapsed_subtasks": true,
                "filter": { "and": [{ "prop": "p33333333", "op": "is", "value": true }] },
                "sort": [{ "prop": "updated", "dir": "desc" }]
            }),
            &schema,
        )
        .expect("list view B should clean");

        assert_eq!(view_a["group_by"], json!("status"));
        assert_eq!(view_b["group_by"], json!("assignee"));
        assert_eq!(view_a["is_default"], json!(true));
        assert_eq!(view_b["is_default"], json!(false));
        assert_ne!(view_a["visible_cols"], view_b["visible_cols"]);
        assert_ne!(view_a["filter"], view_b["filter"]);
        assert_ne!(view_a["sort"], view_b["sort"]);
        assert_eq!(view_a["collapsed_subtasks"], json!(false));
        assert_eq!(view_b["collapsed_subtasks"], json!(true));

        let ov = clean_view(&json!({ "name": "개요", "type": "overview" }), &schema).unwrap();
        let gantt = clean_view(&json!({ "name": "간트", "type": "gantt", "scale": "quarter" }), &schema).unwrap();
        assert_eq!(ov["type"], json!("overview"));
        assert_eq!(gantt["scale"], json!("quarter"));
    }
}

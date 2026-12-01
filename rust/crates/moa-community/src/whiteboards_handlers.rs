use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;

use axum::extract::{Extension, Multipart, Path as AxumPath, Query, State};
use axum::http::header::{CACHE_CONTROL, CONTENT_SECURITY_POLICY};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use base64::Engine;
use chrono::{DateTime, Utc};
use hmac::{Hmac, Mac};
use serde::Serialize;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use sqlx::{FromRow, PgPool, Postgres, QueryBuilder};
use uuid::Uuid;

use moa_core::authz::{can_community_write, PermissionSpec};
use moa_core::security::{constant_time_eq, csrf_token, random_hex_token, sha256_hex};
use moa_core::sensitive::scan_file_sensitive;
use moa_core::storage::{new_stored_name, storage_path_for, tmp_dir_for};
use moa_core::upload::MAX_DAILY_QUOTA_BYTES;
use moa_core::RequestContext;
use moa_db::models::UserRow;
use moa_web::assets::{asset_hash_12, asset_url};
use moa_web::html::escape_html;

use crate::authz::{
    decide_attachment_read, decide_attachment_upload, decide_page_change, decide_page_read,
    MSG_BAD_REQUEST, MSG_FORBIDDEN, MSG_NOT_FOUND,
};
use crate::boards_handlers::{to_auth_page_row, to_auth_user};
use crate::context::{
    audit_community, bad_req, json_err, no_store_html, parse_design_prefs, parse_uuid_str,
    require_community, CommunityState,
};
use crate::save_doc::{community_save_doc_in_tx, SaveDocInput, SaveDocOptions};
use crate::shared_sql::{
    community_attachments_sensitive, community_page_row, community_search_pages_where,
    effective_share_viewer_id, load_user_permissions, push_share_rank_join, PageRow,
};

type HmacSha256 = Hmac<Sha256>;

const ZERO_HASH: &str = "0000000000000000000000000000000000000000000000000000000000000000";
const MAX_ELEMENTS: i64 = 5000;
const MAX_SCENE_BYTES: usize = 4_194_304;
const MAX_ELEMENT_JSON_BYTES: usize = 65_536;
const MAX_PNG_UPLOAD_BYTES: usize = 10_485_760;
const MAX_PREVIEW_BYTES: usize = 786_432;
const ATTACHMENTS_AREA: &str = "attachments";

const WHITEBOARD_CSP: &str = "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self' data: blob:; font-src 'self' data:; connect-src 'self'; frame-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'self'";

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
    "pressures",
    "simulatePressure",
    "lastCommittedPoint",
    "startBinding",
    "endBinding",
    "startArrowhead",
    "endArrowhead",
    "elbowed",
    "fixedSegments",
    "startIsSpecial",
    "endIsSpecial",
    "name",
];

#[derive(Debug, Clone, FromRow)]
struct WhiteboardRow {
    id: i64,
    public_id: Uuid,
    version_no: i32,
    state: String,
    last_seq: i64,
    locked_by: Option<i64>,
    locked_at: Option<DateTime<Utc>>,
}

#[derive(Debug, FromRow)]
struct PresenceRow {
    id: i64,
    name: String,
}

#[derive(Debug, Serialize, FromRow)]
struct VersionListRow {
    version_no: i32,
    state: String,
    locked_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Serialize, FromRow)]
struct SnapshotHashRow {
    scene_sha256: String,
    png_sha256: String,
    chain_head: String,
}

#[derive(Debug, FromRow)]
struct ExistingElementRow {
    #[sqlx(rename = "type")]
    el_type: String,
    version: i32,
    version_nonce: i64,
    data: Value,
    updated_seq: i64,
    data_text_len: i64,
}

#[derive(Debug, FromRow)]
struct EventRow {
    seq: i64,
    element_id: String,
    op: String,
    actor_id: i64,
    actor_name: String,
    at_utc: String,
    element_version: i32,
    data: Value,
    prev_hash: String,
    hash: String,
}

#[derive(Debug, FromRow)]
struct ChangeRow {
    data: Value,
    updated_seq: i64,
}

#[derive(Debug, FromRow)]
struct ElementAuthorRow {
    element_id: String,
    created_by: i64,
    created_seq: i64,
    updated_by: i64,
    updated_seq: i64,
    created_name: String,
    updated_name: String,
}

#[derive(Debug, Serialize, FromRow)]
struct ParticipantRow {
    actor_id: i64,
    name: String,
    events: i64,
}

#[derive(Debug, Serialize, FromRow)]
struct WorkWhiteboardListRow {
    page_id: Uuid,
    title: String,
    project_id: Uuid,
    id: Uuid,
    kind: String,
    version_no: i32,
    state: String,
    locked_at: Option<DateTime<Utc>>,
    element_count: i64,
}

#[derive(Debug, FromRow)]
struct SnapshotPngAttachmentRow {
    public_id: Uuid,
    page_id: i64,
    stored_name: String,
    sha256: String,
    deleted_at: Option<DateTime<Utc>>,
    purged_at: Option<DateTime<Utc>>,
}

#[derive(Debug, FromRow)]
struct MinutesRequestRow {
    whiteboard_id: i64,
    actor_id: i64,
    body_sha256: String,
    doc_version: i32,
}

#[derive(Debug, FromRow)]
struct SeqActorRow {
    seq: i64,
    name: String,
}

#[derive(Debug, FromRow)]
struct SnapshotEvidenceRow {
    scene: Value,
    scene_sha256: String,
    chain_head: String,
    png_id: Uuid,
}

#[derive(Serialize)]
struct TicketPayload<'a> {
    v: i64,
    origin: &'a str,
    exp: i64,
    room: String,
    uid: i64,
    name: &'a str,
    draw: bool,
    nonce: String,
}

fn target_title_30(title: &str) -> String {
    title.chars().take(30).collect()
}

fn truncate_utf8_bytes(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

fn parse_query_int(
    query: &HashMap<String, String>,
    key: &str,
    default: i64,
    min: i64,
    max: i64,
) -> Result<i64, Response> {
    let Some(raw) = query.get(key) else {
        return Ok(default);
    };
    if raw.is_empty() || raw.len() > 15 || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return Err(bad_req(MSG_BAD_REQUEST));
    }
    let Ok(val) = raw.parse::<i64>() else {
        return Err(bad_req("순번과 판 번호를 확인해 주세요."));
    };
    if val < min || val > max {
        return Err(bad_req("순번과 판 번호를 확인해 주세요."));
    }
    Ok(val)
}

fn parse_optional_version(query: &HashMap<String, String>) -> Result<Option<i32>, Response> {
    if !query.contains_key("version_no") {
        return Ok(None);
    }
    let v = parse_query_int(query, "version_no", 1, 1, 2_147_483_646)?;
    Ok(Some(v as i32))
}

fn canonical_json(val: &Value) -> String {
    fn write_val(v: &Value, out: &mut String) {
        match v {
            Value::Null => out.push_str("null"),
            Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
            Value::Number(n) => {
                if let Some(i) = n.as_i64() {
                    let _ = write!(out, "{i}");
                } else if let Some(u) = n.as_u64() {
                    let _ = write!(out, "{u}");
                } else if let Some(f) = n.as_f64() {
                    if f == 0.0 {
                        out.push('0');
                    } else if let Ok(s) = serde_json::to_string(n) {
                        out.push_str(&s);
                    } else {
                        out.push_str("null");
                    }
                }
            }
            Value::String(s) => {
                if let Ok(escaped) = serde_json::to_string(s) {
                    out.push_str(&escaped);
                }
            }
            Value::Array(arr) => {
                out.push('[');
                for (idx, item) in arr.iter().enumerate() {
                    if idx > 0 {
                        out.push(',');
                    }
                    write_val(item, out);
                }
                out.push(']');
            }
            Value::Object(map) => {
                let mut entries: Vec<(&String, &Value)> = map.iter().collect();
                entries.sort_by(|a, b| a.0.cmp(b.0));
                out.push('{');
                for (idx, (k, val_item)) in entries.iter().enumerate() {
                    if idx > 0 {
                        out.push(',');
                    }
                    if let Ok(ek) = serde_json::to_string(k) {
                        out.push_str(&ek);
                    }
                    out.push(':');
                    write_val(val_item, out);
                }
                out.push('}');
            }
        }
    }
    let mut out = String::new();
    write_val(val, &mut out);
    out
}

fn compute_event_hash(
    prev_hash: &str,
    seq: i64,
    element_id: &str,
    op: &str,
    actor_id: i64,
    at_utc: &str,
    element_version: i32,
    data_canonical: &str,
) -> String {
    let data_sha256 = sha256_hex(data_canonical.as_bytes());
    let payload = json!({
        "prev": prev_hash,
        "seq": seq,
        "element": element_id,
        "op": op,
        "actor": actor_id,
        "at": at_utc,
        "version": element_version,
        "data_sha256": data_sha256,
    });
    sha256_hex(canonical_json(&payload).as_bytes())
}

fn is_ref_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn is_valid_color_str(s: &str) -> bool {
    if s == "transparent" {
        return true;
    }
    let Some(hex_part) = s.strip_prefix('#') else {
        return false;
    };
    (3..=8).contains(&hex_part.len()) && hex_part.bytes().all(|b| b.is_ascii_hexdigit())
}

fn is_valid_element_link(s: &str) -> bool {
    if s.len() > 2048 || s.bytes().any(|b| b <= 0x20 || b == 0x7f) {
        return false;
    }
    let lower = s.to_ascii_lowercase();
    lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("mailto:")
        || (s.starts_with('/') && !s.starts_with("//"))
}

fn check_depth_and_numbers(v: &Value, depth: usize) -> Result<(), &'static str> {
    if depth > 8 {
        return Err("bad_value");
    }
    match v {
        Value::Null | Value::Bool(_) | Value::String(_) => Ok(()),
        Value::Number(n) => {
            let f = n.as_f64().ok_or("bad_value")?;
            if !f.is_finite() || f.abs() > 1.0e13 {
                return Err("bad_value");
            }
            Ok(())
        }
        Value::Array(arr) => {
            for item in arr {
                check_depth_and_numbers(item, depth + 1)?;
            }
            Ok(())
        }
        Value::Object(map) => {
            for val in map.values() {
                check_depth_and_numbers(val, depth + 1)?;
            }
            Ok(())
        }
    }
}

fn validate_element(input: &Value) -> Result<Value, &'static str> {
    let Some(obj) = input.as_object() else {
        return Err("bad_element");
    };
    let mut filtered = Map::new();
    for (k, v) in obj {
        if ALLOWED_ELEMENT_KEYS.contains(&k.as_str()) {
            filtered.insert(k.clone(), v.clone());
        }
    }

    let id = filtered
        .get("id")
        .and_then(Value::as_str)
        .filter(|s| is_ref_id(s))
        .ok_or("unsupported_element")?;
    let _ = id;
    let el_type = filtered
        .get("type")
        .and_then(Value::as_str)
        .filter(|t| ALLOWED_ELEMENT_TYPES.contains(t))
        .ok_or("unsupported_element")?;

    for key in [
        "x",
        "y",
        "width",
        "height",
        "angle",
        "strokeWidth",
        "roughness",
        "opacity",
        "updated",
        "seed",
    ] {
        let f = filtered
            .get(key)
            .and_then(Value::as_f64)
            .ok_or("bad_geometry")?;
        if !f.is_finite() || f.abs() > 1.0e13 {
            return Err("bad_geometry");
        }
        if matches!(key, "width" | "height" | "strokeWidth" | "opacity") && f < 0.0 {
            return Err("bad_geometry");
        }
    }

    let x = filtered["x"].as_f64().unwrap_or(0.0);
    let y = filtered["y"].as_f64().unwrap_or(0.0);
    let width = filtered["width"].as_f64().unwrap_or(0.0);
    let height = filtered["height"].as_f64().unwrap_or(0.0);
    let opacity = filtered["opacity"].as_f64().unwrap_or(0.0);
    let version = filtered
        .get("version")
        .and_then(Value::as_i64)
        .ok_or("bad_version")?;
    let version_nonce = filtered
        .get("versionNonce")
        .and_then(Value::as_i64)
        .ok_or("bad_version")?;
    if x.abs() > 10_000_000.0
        || y.abs() > 10_000_000.0
        || width > 1_000_000.0
        || height > 1_000_000.0
        || opacity > 100.0
        || !(1..=2_147_483_646).contains(&version)
        || !(0..=4_294_967_295).contains(&version_nonce)
        || filtered.get("isDeleted").and_then(Value::as_bool).is_none()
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
            if !is_valid_element_link(s) {
                return Err("bad_link");
            }
        }
    }

    for key in [
        "groupIds",
        "boundElements",
        "points",
        "pressures",
        "fixedSegments",
    ] {
        if let Some(val) = filtered.get(key) {
            if !val.is_null() {
                let arr = val.as_array().ok_or("too_many_points")?;
                if arr.len() > 5000 {
                    return Err("too_many_points");
                }
            }
        }
    }

    let style_rules: &[(&str, &[&str])] = &[
        ("fillStyle", &["hachure", "cross-hatch", "solid", "zigzag"]),
        ("strokeStyle", &["solid", "dashed", "dotted"]),
        ("textAlign", &["left", "center", "right"]),
        ("verticalAlign", &["top", "middle", "bottom"]),
    ];
    for (key, allowed_vals) in style_rules {
        if let Some(val) = filtered.get(*key) {
            if !val.is_null() {
                let s = val.as_str().ok_or("bad_style")?;
                if !allowed_vals.contains(&s) {
                    return Err("bad_style");
                }
            }
        }
    }

    for key in ["frameId", "containerId"] {
        if let Some(val) = filtered.get(key) {
            if !val.is_null() {
                let s = val.as_str().ok_or("bad_reference")?;
                if !is_ref_id(s) {
                    return Err("bad_reference");
                }
            }
        }
    }

    if let Some(groups) = filtered.get("groupIds").and_then(Value::as_array) {
        for g in groups {
            let s = g.as_str().ok_or("bad_group")?;
            if !is_ref_id(s) {
                return Err("bad_group");
            }
        }
    }

    if let Some(idx_val) = filtered.get("index") {
        if !idx_val.is_null() {
            let s = idx_val.as_str().ok_or("bad_index")?;
            if s.is_empty() || s.len() > 256 || !s.bytes().all(|b| b.is_ascii_alphanumeric()) {
                return Err("bad_index");
            }
        }
    }

    if let Some(bounds) = filtered.get("boundElements").and_then(Value::as_array) {
        for bound in bounds {
            let bobj = bound.as_object().ok_or("bad_binding")?;
            if !bobj.keys().all(|k| k == "id" || k == "type") {
                return Err("bad_binding");
            }
            let bid = bobj.get("id").and_then(Value::as_str).ok_or("bad_binding")?;
            if !is_ref_id(bid) {
                return Err("bad_binding");
            }
            let btype = bobj
                .get("type")
                .and_then(Value::as_str)
                .ok_or("bad_binding")?;
            if !matches!(btype, "arrow" | "text") {
                return Err("bad_binding");
            }
        }
    }

    for key in ["startBinding", "endBinding"] {
        if let Some(val) = filtered.get(key) {
            if !val.is_null() {
                let bobj = val.as_object().ok_or("bad_binding")?;
                if !bobj
                    .keys()
                    .all(|k| matches!(k.as_str(), "elementId" | "focus" | "gap" | "fixedPoint"))
                {
                    return Err("bad_binding");
                }
                let eid = bobj
                    .get("elementId")
                    .and_then(Value::as_str)
                    .ok_or("bad_binding")?;
                if !is_ref_id(eid) {
                    return Err("bad_binding");
                }
                for nkey in ["focus", "gap"] {
                    if let Some(nv) = bobj.get(nkey) {
                        if !nv.is_null() {
                            let f = nv.as_f64().ok_or("bad_binding")?;
                            if !f.is_finite() || f.abs() > 1_000_000.0 {
                                return Err("bad_binding");
                            }
                        }
                    }
                }
            }
        }
    }

    if let Some(points) = filtered.get("points").and_then(Value::as_array) {
        for pt in points {
            let arr = pt.as_array().ok_or("bad_point")?;
            if arr.len() != 2 {
                return Err("bad_point");
            }
            for coord in arr {
                let f = coord.as_f64().ok_or("bad_point")?;
                if !f.is_finite() || f.abs() > 10_000_000.0 {
                    return Err("bad_point");
                }
            }
        }
    }

    if el_type == "text" {
        if filtered.get("text").and_then(Value::as_str).is_none() {
            return Err("bad_text_style");
        }
        let ff = filtered
            .get("fontFamily")
            .and_then(Value::as_i64)
            .ok_or("bad_text_style")?;
        if !matches!(ff, 1 | 2 | 3 | 5 | 6 | 7 | 8) {
            return Err("bad_text_style");
        }
        let fs = filtered
            .get("fontSize")
            .and_then(Value::as_f64)
            .ok_or("bad_text_style")?;
        if !fs.is_finite() || !(1.0..=1000.0).contains(&fs) {
            return Err("bad_text_style");
        }
    }

    let out = Value::Object(filtered);
    check_depth_and_numbers(&out, 0)?;
    if canonical_json(&out).len() > MAX_ELEMENT_JSON_BYTES {
        return Err("element_too_large");
    }
    Ok(out)
}

fn describe_graph(elements: &[Value]) -> Value {
    let mut live_order: Vec<String> = Vec::new();
    let mut live_map: HashMap<String, &Map<String, Value>> = HashMap::new();
    let mut labels_order: Vec<String> = Vec::new();
    let mut labels_map: HashMap<String, String> = HashMap::new();
    let mut frames: Vec<Value> = Vec::new();

    for e in elements {
        let Some(obj) = e.as_object() else {
            continue;
        };
        if obj.get("isDeleted").and_then(Value::as_bool) == Some(true) {
            continue;
        }
        let Some(id) = obj.get("id").and_then(Value::as_str) else {
            continue;
        };
        if !live_map.contains_key(id) {
            live_order.push(id.to_string());
        }
        live_map.insert(id.to_string(), obj);
    }

    for id in &live_order {
        let Some(obj) = live_map.get(id) else {
            continue;
        };
        let btype = obj.get("type").and_then(Value::as_str).unwrap_or("");
        if btype == "text" {
            let target = obj
                .get("containerId")
                .and_then(Value::as_str)
                .unwrap_or(id.as_str())
                .to_string();
            let text = obj.get("text").and_then(Value::as_str).unwrap_or("");
            if !labels_map.contains_key(&target) {
                labels_order.push(target.clone());
            }
            labels_map.entry(target).or_default().push_str(text);
        }
        if btype == "frame" {
            let name = obj
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("안건");
            frames.push(json!({ "id": id, "name": name }));
        }
    }

    fn quote_mermaid(s: &str) -> String {
        let mut out = String::with_capacity(s.len());
        for ch in s.chars() {
            match ch {
                '&' => out.push_str("&amp;"),
                '"' => out.push_str("&quot;"),
                '<' => out.push_str("&lt;"),
                '>' => out.push_str("&gt;"),
                '[' => out.push_str("&#91;"),
                ']' => out.push_str("&#93;"),
                '\r' => {}
                '\n' => out.push(' '),
                _ => out.push(ch),
            }
        }
        out
    }

    let mut mermaid = vec!["flowchart LR".to_string()];
    let mut node_ids: HashMap<String, String> = HashMap::new();
    let mut nodes: Vec<Value> = Vec::new();
    let mut summary_lines: Vec<String> = Vec::new();

    for id in &labels_order {
        let Some(obj) = live_map.get(id) else {
            continue;
        };
        let btype = obj.get("type").and_then(Value::as_str).unwrap_or("");
        if !matches!(btype, "rectangle" | "diamond" | "ellipse" | "text") {
            continue;
        }
        let label = labels_map.get(id).map(String::as_str).unwrap_or("");
        if label.trim().is_empty() {
            continue;
        }
        let nid = format!("n{}", node_ids.len());
        node_ids.insert(id.clone(), nid.clone());
        let frame_id = obj
            .get("frameId")
            .and_then(Value::as_str)
            .map(|s| Value::String(s.to_string()))
            .unwrap_or(Value::Null);
        nodes.push(json!({
            "id": id,
            "text": label,
            "frame_id": frame_id,
        }));
        summary_lines.push(label.to_string());
        let clipped: String = label.chars().take(300).collect();
        mermaid.push(format!("  {nid}[\"{}\"]", quote_mermaid(&clipped)));
    }

    let mut edges: Vec<Value> = Vec::new();
    for id in &live_order {
        let Some(obj) = live_map.get(id) else {
            continue;
        };
        if obj.get("type").and_then(Value::as_str) != Some("arrow") {
            continue;
        }
        let Some(from) = obj
            .get("startBinding")
            .and_then(|v| v.get("elementId"))
            .and_then(Value::as_str)
        else {
            continue;
        };
        let Some(to) = obj
            .get("endBinding")
            .and_then(|v| v.get("elementId"))
            .and_then(Value::as_str)
        else {
            continue;
        };
        let (Some(from_nid), Some(to_nid)) = (node_ids.get(from), node_ids.get(to)) else {
            continue;
        };
        let label = labels_map.get(id).map(String::as_str).unwrap_or("");
        edges.push(json!({
            "id": id,
            "from": from,
            "to": to,
            "text": label,
        }));
        if label.is_empty() {
            mermaid.push(format!("  {from_nid} --> {to_nid}"));
        } else {
            let clipped: String = label.chars().take(100).collect();
            mermaid.push(format!(
                "  {from_nid} -->|\"{}\"| {to_nid}",
                quote_mermaid(&clipped)
            ));
        }
    }

    json!({
        "nodes": nodes,
        "connections": edges,
        "frames": frames,
        "summary": summary_lines.join("\n"),
        "mermaid": mermaid.join("\n"),
    })
}

async fn resolve_work_project_page(
    state: &CommunityState,
    ctx: &RequestContext,
    user: &UserRow,
    perms: &[PermissionSpec],
    id_str: &str,
    write: bool,
) -> Result<PageRow, Response> {
    let Some(public_id) = parse_uuid_str(id_str) else {
        return Err(json_err(
            StatusCode::NOT_FOUND,
            "볼 수 있는 업무 문서를 찾지 못했습니다.",
        ));
    };

    let pool = state.db.pool();
    let mut qb: QueryBuilder<'_, Postgres> = QueryBuilder::new(
        "SELECT p.id \
           FROM community.pages p \
           JOIN community.spaces s ON s.id = p.space_id \
           LEFT JOIN public.users owner ON owner.id = s.owner_user_id \
           LEFT JOIN community.spaces pb ON pb.id = p.published_board_id",
    );
    push_share_rank_join(&mut qb, effective_share_viewer_id(user));
    qb.push(" WHERE p.public_id = ");
    qb.push_bind(public_id);
    qb.push(" AND p.deleted_at IS NULL AND s.is_active AND s.kind IN ('personal', 'team') AND p.visibility <> 'published' AND ");
    community_search_pages_where(&mut qb, user, perms);

    let found: Option<i64> = match qb.build_query_scalar().fetch_optional(pool).await {
        Ok(id) => id,
        Err(_) => return Err(json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류")),
    };
    if found.is_none() {
        return Err(json_err(
            StatusCode::NOT_FOUND,
            "볼 수 있는 업무 문서를 찾지 못했습니다.",
        ));
    }

    let row = match community_page_row(pool, public_id, user).await {
        Ok(Some(r)) => r,
        Ok(None) => {
            return Err(json_err(
                StatusCode::NOT_FOUND,
                "볼 수 있는 업무 문서를 찾지 못했습니다.",
            ));
        }
        Err(_) => return Err(json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류")),
    };

    let auth_u = to_auth_user(user);
    let auth_row = to_auth_page_row(&row);
    if !decide_page_read(&auth_u, &auth_row, perms).0 {
        return Err(json_err(
            StatusCode::NOT_FOUND,
            "볼 수 있는 업무 문서를 찾지 못했습니다.",
        ));
    }

    if row.db_row_purpose.as_deref() != Some("project")
        || row.database_id.is_none()
        || row.external_key.is_some()
    {
        return Err(json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND));
    }

    if write && (!can_community_write(&user.role) || !decide_page_change(&auth_u, &auth_row, perms).0) {
        audit_community(
            state,
            ctx,
            Some(user),
            "whiteboard.change",
            Some("page"),
            Some(row.id),
            None,
            "deny",
            Some("refused"),
            Some(&json!({ "cause": "read_only" })),
            "회의 그림판 쓰기 거부",
        )
        .await;
        return Err(json_err(StatusCode::FORBIDDEN, MSG_FORBIDDEN));
    }

    Ok(row)
}

async fn load_board<'e, E>(
    ex: E,
    page_id: i64,
    version: Option<i32>,
    for_update: bool,
) -> Result<Option<WhiteboardRow>, sqlx::Error>
where
    E: sqlx::Executor<'e, Database = Postgres>,
{
    let lock = if for_update { " FOR UPDATE" } else { "" };
    if let Some(v) = version {
        let sql = format!(
            "SELECT id, public_id, version_no, state, last_seq, locked_by, locked_at \
               FROM community.whiteboards \
              WHERE page_id = $1 AND version_no = $2 \
              ORDER BY version_no DESC LIMIT 1{lock}"
        );
        sqlx::query_as::<_, WhiteboardRow>(&sql)
            .bind(page_id)
            .bind(v)
            .fetch_optional(ex)
            .await
    } else {
        let sql = format!(
            "SELECT id, public_id, version_no, state, last_seq, locked_by, locked_at \
               FROM community.whiteboards \
              WHERE page_id = $1 \
              ORDER BY version_no DESC LIMIT 1{lock}"
        );
        sqlx::query_as::<_, WhiteboardRow>(&sql)
            .bind(page_id)
            .fetch_optional(ex)
            .await
    }
}

async fn load_board_elements<'e, E>(ex: E, board_id: i64) -> Result<Vec<Value>, sqlx::Error>
where
    E: sqlx::Executor<'e, Database = Postgres>,
{
    sqlx::query_scalar(
        "SELECT data FROM community.whiteboard_elements \
          WHERE whiteboard_id = $1 \
          ORDER BY (data->>'index') COLLATE \"C\", element_id COLLATE \"C\"",
    )
    .bind(board_id)
    .fetch_all(ex)
    .await
}

async fn append_board_event(
    tx: &mut sqlx::Transaction<'_, Postgres>,
    board: &mut WhiteboardRow,
    element: &Value,
    user: &UserRow,
    is_new: bool,
) -> Result<(), sqlx::Error> {
    let seq = board.last_seq + 1;
    let prev_hash: String = sqlx::query_scalar(
        "SELECT hash FROM community.whiteboard_events WHERE whiteboard_id = $1 ORDER BY seq DESC LIMIT 1",
    )
    .bind(board.id)
    .fetch_optional(&mut **tx)
    .await?
    .unwrap_or_else(|| ZERO_HASH.to_string());

    let at_utc: String = sqlx::query_scalar(
        "SELECT to_char(now() AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"')",
    )
    .fetch_one(&mut **tx)
    .await?;

    let el_id = element["id"].as_str().unwrap_or("");
    let el_type = element["type"].as_str().unwrap_or("");
    let el_version = element["version"].as_i64().unwrap_or(1) as i32;
    let el_nonce = element["versionNonce"].as_i64().unwrap_or(0);
    let is_deleted = element["isDeleted"].as_bool().unwrap_or(false);
    let op = if is_new {
        "create"
    } else if is_deleted {
        "delete"
    } else {
        "update"
    };

    let canonical_data = canonical_json(element);
    let event_hash = compute_event_hash(
        &prev_hash,
        seq,
        el_id,
        op,
        user.id,
        &at_utc,
        el_version,
        &canonical_data,
    );

    sqlx::query(
        "INSERT INTO community.whiteboard_events \
             (whiteboard_id, seq, element_id, op, actor_id, at, element_version, data, prev_hash, hash) \
         VALUES ($1, $2, $3, $4, $5, CAST($6 AS timestamptz), $7, $8, $9, $10)",
    )
    .bind(board.id)
    .bind(seq)
    .bind(el_id)
    .bind(op)
    .bind(user.id)
    .bind(&at_utc)
    .bind(el_version)
    .bind(element)
    .bind(&prev_hash)
    .bind(&event_hash)
    .execute(&mut **tx)
    .await?;

    sqlx::query(
        "INSERT INTO community.whiteboard_elements \
             (whiteboard_id, element_id, type, version, version_nonce, is_deleted, data, \
              created_by, created_seq, updated_by, updated_seq) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $8, $9) \
         ON CONFLICT (whiteboard_id, element_id) DO UPDATE \
           SET version = EXCLUDED.version, \
               version_nonce = EXCLUDED.version_nonce, \
               is_deleted = EXCLUDED.is_deleted, \
               data = EXCLUDED.data, \
               updated_by = EXCLUDED.updated_by, \
               updated_seq = EXCLUDED.updated_seq, \
               updated_at = now()",
    )
    .bind(board.id)
    .bind(el_id)
    .bind(el_type)
    .bind(el_version)
    .bind(el_nonce)
    .bind(is_deleted)
    .bind(element)
    .bind(user.id)
    .bind(seq)
    .execute(&mut **tx)
    .await?;

    board.last_seq = seq;
    sqlx::query("UPDATE community.whiteboards SET last_seq = $1 WHERE id = $2")
        .bind(seq)
        .bind(board.id)
        .execute(&mut **tx)
        .await?;

    Ok(())
}

async fn read_whiteboard_payload(
    pool: &PgPool,
    user: &UserRow,
    perms: &[PermissionSpec],
    page: &PageRow,
    id_str: &str,
    version: Option<i32>,
) -> Result<Value, sqlx::Error> {
    let auth_u = to_auth_user(user);
    let auth_row = to_auth_page_row(page);
    let can_edit = can_community_write(&user.role) && decide_page_change(&auth_u, &auth_row, perms).0;

    let Some(board) = load_board(pool, page.id, version, false).await? else {
        return Ok(json!({
            "board": Value::Null,
            "elements": [],
            "can": { "create": can_edit }
        }));
    };

    sqlx::query(
        "INSERT INTO community.whiteboard_presence (whiteboard_id, user_id) \
         VALUES ($1, $2) \
         ON CONFLICT (whiteboard_id, user_id) DO UPDATE \
           SET seen_at = now() \
         WHERE community.whiteboard_presence.seen_at < now() - interval '5 seconds'",
    )
    .bind(board.id)
    .bind(user.id)
    .execute(pool)
    .await?;

    let presence_rows = sqlx::query_as::<_, PresenceRow>(
        "SELECT u.id, COALESCE(u.display_name, u.username) AS name \
           FROM community.whiteboard_presence p \
           JOIN public.users u ON u.id = p.user_id \
          WHERE p.whiteboard_id = $1 AND p.seen_at > now() - interval '20 seconds' \
          ORDER BY u.id LIMIT 100",
    )
    .bind(board.id)
    .fetch_all(pool)
    .await?;
    let presence: Vec<Value> = presence_rows
        .into_iter()
        .map(|p| json!({ "id": p.id, "name": p.name }))
        .collect();

    let snapshot = sqlx::query_as::<_, SnapshotHashRow>(
        "SELECT scene_sha256, png_sha256, chain_head FROM community.whiteboard_snapshots WHERE whiteboard_id = $1",
    )
    .bind(board.id)
    .fetch_optional(pool)
    .await?;

    let locked_by_name: Option<String> = match board.locked_by {
        Some(uid) => sqlx::query_scalar(
            "SELECT COALESCE(display_name, username) FROM public.users WHERE id = $1",
        )
        .bind(uid)
        .fetch_optional(pool)
        .await?
        .flatten(),
        None => None,
    };

    let elements = load_board_elements(pool, board.id).await?;
    let versions = sqlx::query_as::<_, VersionListRow>(
        "SELECT version_no, state, locked_at \
           FROM community.whiteboards \
          WHERE page_id = $1 \
          ORDER BY version_no DESC LIMIT 100",
    )
    .bind(page.id)
    .fetch_all(pool)
    .await?;

    Ok(json!({
        "board": {
            "id": board.public_id,
            "version_no": board.version_no,
            "state": board.state,
            "last_seq": board.last_seq,
            "locked_at": board.locked_at,
            "locked_by_name": locked_by_name,
            "snapshot": snapshot,
        },
        "title": page.title,
        "page_id": id_str,
        "doc_version": page.doc_version,
        "elements": elements,
        "can": {
            "draw": can_edit && board.state == "open",
            "confirm": can_edit && board.state == "open",
            "new_version": can_edit && board.state == "locked",
            "minutes": can_edit && board.state == "locked",
        },
        "presence": presence,
        "versions": versions,
    }))
}

async fn audit_whiteboard(
    state: &CommunityState,
    ctx: &RequestContext,
    user: &UserRow,
    action: &str,
    page: &PageRow,
    board: &WhiteboardRow,
    extra: Option<Map<String, Value>>,
) {
    let mut detail = extra.unwrap_or_default();
    detail.insert("version_no".to_string(), json!(board.version_no));
    detail.insert("last_seq".to_string(), json!(board.last_seq));
    let full_action = format!("whiteboard.{action}");
    let title = target_title_30(&page.title);
    audit_community(
        state,
        ctx,
        Some(user),
        &full_action,
        Some("page"),
        Some(page.id),
        Some(&title),
        "allow",
        None,
        Some(&Value::Object(detail)),
        "회의 그림판 작업",
    )
    .await;
}

async fn latest_locked_version(pool: &PgPool, page_id: i64) -> Result<Option<i32>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT version_no FROM community.whiteboards \
          WHERE page_id = $1 AND state = 'locked' \
          ORDER BY version_no DESC LIMIT 1",
    )
    .bind(page_id)
    .fetch_optional(pool)
    .await
}

fn parse_png_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 24 || !bytes.starts_with(b"\x89PNG\r\n\x1a\n") || &bytes[12..16] != b"IHDR" {
        return None;
    }
    let w = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    let h = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
    Some((w, h))
}

fn is_attachment_wide(row: &PageRow) -> bool {
    if row.space_kind == "team" {
        return false;
    }
    if row.space_kind != "personal" {
        return true;
    }
    if row.visibility == "published" {
        return true;
    }
    match row.published_from.as_deref().unwrap_or(&row.visibility) {
        "private" | "team" => false,
        _ => true,
    }
}

fn initial_scan_status() -> &'static str {
    if std::env::var("SCAN_ENABLED").as_deref() == Ok("1") {
        "pending"
    } else {
        "clean"
    }
}

/// Renders the interactive whiteboard page (`GET /community/p/{id}/whiteboard`).
pub async fn whiteboard_page(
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
        "GET /p/{id}/whiteboard",
        true,
        false,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let perms = match load_user_permissions(state.db.pool(), &session.user.role).await {
        Ok(p) => p,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let page =
        match resolve_work_project_page(&state, &ctx, &session.user, &perms, &id_str, false).await
        {
            Ok(p) => p,
            Err(resp) => return resp,
        };

    let prefs = parse_design_prefs(&headers, session.user.high_contrast);
    let csrf = csrf_token(&session.session_id, &state.config.app_secret);

    let app_css = escape_html(&asset_url(&state.config.public_assets_dir, "app.css"));
    let design_css = escape_html(&asset_url(&state.config.public_assets_dir, "design.css"));
    let design_js = escape_html(&asset_url(&state.config.public_assets_dir, "design.js"));
    let wb_css = escape_html(&asset_url(
        &state.config.public_assets_dir,
        "community/whiteboard.css",
    ));
    let editor_css_base = escape_html(&asset_url(
        &state.config.public_assets_dir,
        "community/vendor/excalidraw/editor.css",
    ));
    let editor_css_hash = asset_hash_12(
        &state.config.public_assets_dir,
        "community/vendor/excalidraw/editor.css",
    );
    let editor_css = if editor_css_hash.is_empty() {
        editor_css_base
    } else {
        format!(
            "{}?v={}",
            editor_css_base.split('?').next().unwrap_or(&editor_css_base),
            escape_html(&editor_css_hash)
        )
    };
    let vendor_ver = escape_html(&asset_hash_12(
        &state.config.public_assets_dir,
        "community/vendor/excalidraw/editor.js",
    ));
    let wb_js = escape_html(&asset_url(
        &state.config.public_assets_dir,
        "community/whiteboard.js",
    ));
    let attrs = prefs.html_attrs();
    let id_esc = escape_html(&id_str);
    let title_esc = escape_html(&page.title);
    let csrf_esc = escape_html(&csrf);

    let html = format!(
        r##"<!doctype html>
<html lang="ko"{attrs}><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<title>회의 그림판 · 모아</title>
<link rel="stylesheet" href="{app_css}">
<link rel="stylesheet" href="{design_css}"><script defer src="{design_js}"></script>
<link rel="stylesheet" href="{wb_css}">
<link rel="stylesheet" href="{editor_css}">
</head><body class="whiteboard-page" data-base="/tbox" data-community-base="/community" data-page-id="{id_esc}" data-csrf="{csrf_esc}" data-vendor-version="{vendor_ver}">
<header class="whiteboard-head">
<a class="btn btn--quiet" href="/community/p/{id_esc}">작업으로</a>
<h1>{title_esc} <span id="whiteboard-version"></span></h1>
<span id="whiteboard-presence" class="muted"></span>
<div class="whiteboard-actions" role="group" aria-label="그림판 보기와 저장">
<select id="whiteboard-versions" aria-label="판 고르기"></select>
<button class="btn btn--quiet" id="whiteboard-fit" type="button">전체 보기</button>
<button class="btn btn--quiet" id="whiteboard-element-toggle" type="button" aria-expanded="false" aria-controls="whiteboard-elements">글과 요소</button>
<button class="btn btn--quiet" id="whiteboard-history" type="button" aria-expanded="false" aria-controls="whiteboard-records">그린 순서</button>
<button class="btn btn--quiet" id="whiteboard-recover" type="button" hidden>내 그림 보관</button>
<button class="btn" id="whiteboard-confirm" type="button" hidden>판 확정</button>
<button class="btn" id="whiteboard-new" type="button" hidden>새 판에서 이어 그리기</button>
</div>
</header>
<div class="whiteboard-statusbar"><p id="whiteboard-status" class="whiteboard-status" role="status" aria-atomic="true">그림판을 불러오고 있어요…</p>
<span id="whiteboard-connection" class="whiteboard-connection" role="status">연결 확인 중</span></div>
<details id="whiteboard-diagnostics" class="whiteboard-diagnostics"><summary>이 창의 성능 진단</summary>
<p>최근 동작별 최대 120회 측정만 이 창에 남아요. 글·이름·식별자와 외부 전송은 없어요. 장면 API 갱신 시간은 실제 화면 표시나 INP 측정과 달라요.</p>
<pre id="whiteboard-diagnostic-values"></pre><button class="btn btn--quiet btn--small" id="whiteboard-diagnostic-refresh" type="button">측정 새로 보기</button></details>
<main class="whiteboard-main"><div id="whiteboard-canvas" aria-label="회의 그림판"></div>
<aside id="whiteboard-elements" class="whiteboard-records" aria-labelledby="whiteboard-elements-title" hidden>
<h2 id="whiteboard-elements-title">글과 요소</h2><p id="whiteboard-element-count"></p><ol id="whiteboard-element-list"></ol>
</aside>
<aside id="whiteboard-records" class="whiteboard-records" aria-label="그린 순서" hidden>
<h2>그린 순서</h2><button class="btn btn--quiet" id="whiteboard-live" type="button">현재 판으로</button>
<p id="whiteboard-fingerprints" class="muted" hidden></p>
<label for="whiteboard-replay">되감기</label><input type="range" id="whiteboard-replay" min="0" max="0" value="0">
<p id="whiteboard-replay-label" class="muted"></p><ol id="whiteboard-event-list"></ol>
</aside></main>
<dialog id="whiteboard-confirm-dialog" aria-labelledby="whiteboard-confirm-title"><form method="dialog">
<h2 id="whiteboard-confirm-title">이 판을 확정할까요?</h2><p>확정하면 이 판은 잠기고 회의 근거로 남아요. 이후에는 새 판에서 이어 그릴 수 있어요.</p>
<p>장면 기록이 원본이며 PNG는 참조 그림으로 함께 보관해요. 원본 지문은 그린 순서에서 확인할 수 있어요.</p>
<p>회의록은 연결한 Claude 앱에서 이 판을 읽어 작성할 수 있어요.</p>
<button class="btn btn--quiet" value="cancel">취소</button><button class="btn" value="confirm">판 확정</button>
</form></dialog>
<script type="module" src="{wb_js}"></script>
</body></html>"##
    );

    let mut resp = no_store_html(StatusCode::OK, html);
    resp.headers_mut().insert(
        CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(WHITEBOARD_CSP),
    );
    resp.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp
}

/// Reads the whiteboard state and presence (`GET /community/api/pages/{id}/whiteboard`).
pub async fn whiteboard_get(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(id_str): AxumPath<String>,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.read",
        "GET /api/pages/{id}/whiteboard",
        false,
        false,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let version = match parse_optional_version(&query) {
        Ok(v) => v,
        Err(resp) => return resp,
    };

    let perms = match load_user_permissions(state.db.pool(), &session.user.role).await {
        Ok(p) => p,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };
    let page =
        match resolve_work_project_page(&state, &ctx, &session.user, &perms, &id_str, false).await
        {
            Ok(p) => p,
            Err(resp) => return resp,
        };

    match read_whiteboard_payload(
        state.db.pool(),
        &session.user,
        &perms,
        &page,
        &id_str,
        version,
    )
    .await
    {
        Ok(payload) => (StatusCode::OK, Json(payload)).into_response(),
        Err(_) => json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    }
}

/// Creates an initial whiteboard or a new open version (`POST /community/api/pages/{id}/whiteboard`,
/// `POST /community/api/pages/{id}/whiteboard/versions`).
pub async fn whiteboard_create(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(id_str): AxumPath<String>,
) -> Response {
    whiteboard_create_inner(&state, &ctx, &headers, &id_str, None, true).await
}

/// Creates a new whiteboard version from an expected locked board (`POST /community/api/pages/{id}/whiteboard/versions`).
pub async fn whiteboard_versions_create(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(id_str): AxumPath<String>,
    body: Result<Json<Value>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let Ok(Json(val)) = body else {
        return bad_req("문서 주소를 확인해 주세요.");
    };
    let Some(expected) = val
        .get("whiteboard_id")
        .and_then(Value::as_str)
        .and_then(parse_uuid_str)
    else {
        return bad_req("문서 주소를 확인해 주세요.");
    };
    whiteboard_create_inner(&state, &ctx, &headers, &id_str, Some(expected), false).await
}

async fn whiteboard_create_inner(
    state: &CommunityState,
    ctx: &RequestContext,
    headers: &HeaderMap,
    id_str: &str,
    expected: Option<Uuid>,
    initial_201: bool,
) -> Response {
    let route_pat = if initial_201 {
        "POST /api/pages/{id}/whiteboard"
    } else {
        "POST /api/pages/{id}/whiteboard/versions"
    };
    let session = match require_community(
        state,
        ctx,
        headers,
        "community.write",
        route_pat,
        false,
        true,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let perms = match load_user_permissions(state.db.pool(), &session.user.role).await {
        Ok(p) => p,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let page = match resolve_work_project_page(state, ctx, &session.user, &perms, id_str, true).await
    {
        Ok(p) => p,
        Err(resp) => return resp,
    };

    let pool = state.db.pool();
    let mut tx = match pool.begin().await {
        Ok(t) => t,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    if sqlx::query("SELECT id FROM community.pages WHERE id = $1 FOR NO KEY UPDATE")
        .bind(page.id)
        .fetch_optional(&mut *tx)
        .await
        .is_err()
    {
        let _ = tx.rollback().await;
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    let page_fresh =
        match resolve_work_project_page(state, ctx, &session.user, &perms, id_str, true).await {
            Ok(p) => p,
            Err(resp) => {
                let _ = tx.rollback().await;
                return resp;
            }
        };

    let old_board = match load_board(&mut *tx, page_fresh.id, None, true).await {
        Ok(b) => b,
        Err(_) => {
            let _ = tx.rollback().await;
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
        }
    };

    if let Some(exp_id) = expected {
        if old_board.as_ref().is_none_or(|b| b.public_id != exp_id) {
            let _ = tx.rollback().await;
            return json_err(StatusCode::CONFLICT, "판이 바뀌었습니다. 새로 열어 주세요.");
        }
    }

    let mut created_audit: Option<(WhiteboardRow, &'static str)> = None;
    if old_board.as_ref().is_none_or(|b| b.state != "open") {
        let next_ver = old_board.as_ref().map_or(1, |b| b.version_no + 1);
        let mut new_board = match sqlx::query_as::<_, WhiteboardRow>(
            "INSERT INTO community.whiteboards (page_id, version_no, created_by) \
             VALUES ($1, $2, $3) \
             RETURNING id, public_id, version_no, state, last_seq, locked_by, locked_at",
        )
        .bind(page_fresh.id)
        .bind(next_ver)
        .bind(session.user.id)
        .fetch_one(&mut *tx)
        .await
        {
            Ok(b) => b,
            Err(_) => {
                let _ = tx.rollback().await;
                return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
            }
        };

        if let Some(ref prev) = old_board {
            let old_els = match load_board_elements(&mut *tx, prev.id).await {
                Ok(e) => e,
                Err(_) => {
                    let _ = tx.rollback().await;
                    return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
                }
            };
            for el in old_els {
                if el.get("isDeleted").and_then(Value::as_bool) != Some(true) {
                    if append_board_event(&mut tx, &mut new_board, &el, &session.user, true)
                        .await
                        .is_err()
                    {
                        let _ = tx.rollback().await;
                        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
                    }
                }
            }
        }
        let action = if old_board.is_none() {
            "create"
        } else {
            "version"
        };
        created_audit = Some((new_board, action));
    }

    if tx.commit().await.is_err() {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    if let Some((board, action)) = created_audit {
        audit_whiteboard(state, ctx, &session.user, action, &page_fresh, &board, None).await;
    }

    match read_whiteboard_payload(pool, &session.user, &perms, &page_fresh, id_str, None).await {
        Ok(payload) => {
            let status = if initial_201 {
                StatusCode::CREATED
            } else {
                StatusCode::OK
            };
            (status, Json(payload)).into_response()
        }
        Err(_) => json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    }
}

/// Lists incremental element changes (`GET /community/api/pages/{id}/whiteboard/changes`).
pub async fn whiteboard_changes(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(id_str): AxumPath<String>,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.read",
        "GET /api/pages/{id}/whiteboard/changes",
        false,
        false,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let after = match parse_query_int(&query, "after", 0, 0, 2_147_483_646) {
        Ok(v) => v,
        Err(resp) => return resp,
    };

    let perms = match load_user_permissions(state.db.pool(), &session.user.role).await {
        Ok(p) => p,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };
    let page =
        match resolve_work_project_page(&state, &ctx, &session.user, &perms, &id_str, false).await
        {
            Ok(p) => p,
            Err(resp) => return resp,
        };

    let Some(board) = load_board(state.db.pool(), page.id, None, false)
        .await
        .ok()
        .flatten()
    else {
        return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND);
    };

    let mut rows = match sqlx::query_as::<_, ChangeRow>(
        "SELECT data, updated_seq \
           FROM community.whiteboard_elements \
          WHERE whiteboard_id = $1 AND updated_seq > $2 \
          ORDER BY updated_seq LIMIT 201",
    )
    .bind(board.id)
    .bind(after)
    .fetch_all(state.db.pool())
    .await
    {
        Ok(r) => r,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let has_more = rows.len() > 200;
    if has_more {
        rows.truncate(200);
    }
    let next_seq = if has_more {
        rows.last().map(|r| r.updated_seq)
    } else {
        None
    };
    let elements: Vec<Value> = rows.into_iter().map(|r| r.data).collect();

    (
        StatusCode::OK,
        Json(json!({
            "whiteboard_id": board.public_id,
            "state": board.state,
            "last_seq": board.last_seq,
            "elements": elements,
            "has_more": has_more,
            "next_seq": next_seq,
        })),
    )
        .into_response()
}

/// Lists whiteboard event log (`GET /community/api/pages/{id}/whiteboard/events`).
pub async fn whiteboard_events(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(id_str): AxumPath<String>,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.read",
        "GET /api/pages/{id}/whiteboard/events",
        false,
        false,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let version = match parse_optional_version(&query) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    let after = match parse_query_int(&query, "after_seq", 0, 0, 2_147_483_646) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    let limit = match parse_query_int(&query, "limit", 200, 1, 500) {
        Ok(v) => v,
        Err(resp) => return resp,
    };

    let perms = match load_user_permissions(state.db.pool(), &session.user.role).await {
        Ok(p) => p,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };
    let page =
        match resolve_work_project_page(&state, &ctx, &session.user, &perms, &id_str, false).await
        {
            Ok(p) => p,
            Err(resp) => return resp,
        };

    match fetch_board_events(state.db.pool(), page.id, version, after, limit, true).await {
        Ok(Some(v)) => (StatusCode::OK, Json(v)).into_response(),
        Ok(None) => json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND),
        Err(_) => json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    }
}

async fn fetch_board_events(
    pool: &PgPool,
    page_id: i64,
    version: Option<i32>,
    after: i64,
    limit: i64,
    include_shapes: bool,
) -> Result<Option<Value>, sqlx::Error> {
    let Some(board) = load_board(pool, page_id, version, false).await? else {
        return Ok(None);
    };

    let raw_rows = sqlx::query_as::<_, EventRow>(
        "SELECT e.seq, e.element_id, e.op, e.actor_id, \
                COALESCE(u.display_name, u.username) AS actor_name, \
                to_char(e.at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS at_utc, \
                e.element_version, e.data, e.prev_hash, e.hash \
           FROM community.whiteboard_events e \
           JOIN public.users u ON u.id = e.actor_id \
          WHERE e.whiteboard_id = $1 AND e.seq > $2 \
          ORDER BY e.seq LIMIT $3",
    )
    .bind(board.id)
    .bind(after)
    .bind(limit + 1)
    .fetch_all(pool)
    .await?;

    let mut out_events = Vec::new();
    let mut bytes = 0usize;
    let mut has_more = false;

    for r in raw_rows {
        let data_len = serde_json::to_string(&r.data).map(|s| s.len()).unwrap_or(0);
        if out_events.len() as i64 >= limit || (!out_events.is_empty() && bytes + data_len > 1_048_576)
        {
            has_more = true;
            break;
        }
        bytes += data_len;
        if include_shapes {
            out_events.push(json!({
                "seq": r.seq,
                "element_id": r.element_id,
                "op": r.op,
                "actor_id": r.actor_id,
                "actor_name": r.actor_name,
                "at_utc": r.at_utc,
                "element_version": r.element_version,
                "data": r.data,
                "prev_hash": r.prev_hash,
                "hash": r.hash,
            }));
        } else {
            let text_raw = r.data.get("text").and_then(Value::as_str).unwrap_or("");
            let clipped: String = text_raw.chars().take(160).collect();
            let el_type = r
                .data
                .get("type")
                .and_then(Value::as_str)
                .map(|s| Value::String(s.to_string()))
                .unwrap_or(Value::Null);
            out_events.push(json!({
                "seq": r.seq,
                "element_id": r.element_id,
                "op": r.op,
                "actor_id": r.actor_id,
                "actor_name": r.actor_name,
                "at_utc": r.at_utc,
                "element_version": r.element_version,
                "prev_hash": r.prev_hash,
                "hash": r.hash,
                "text": clipped,
                "type": el_type,
            }));
        }
    }

    let next_seq = if has_more {
        out_events.last().and_then(|v| v.get("seq")).cloned()
    } else {
        None
    };

    Ok(Some(json!({
        "events": out_events,
        "last_seq": board.last_seq,
        "has_more": has_more,
        "next_seq": next_seq,
    })))
}

/// Pushes element mutations onto an open whiteboard (`POST /community/api/pages/{id}/whiteboard/elements`).
pub async fn whiteboard_elements_push(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(id_str): AxumPath<String>,
    body: Result<Json<Value>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.write",
        "POST /api/pages/{id}/whiteboard/elements",
        false,
        true,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let Ok(Json(val)) = body else {
        return bad_req(MSG_BAD_REQUEST);
    };
    let Some(expected) = val
        .get("whiteboard_id")
        .and_then(Value::as_str)
        .and_then(parse_uuid_str)
    else {
        return bad_req("문서 주소를 확인해 주세요.");
    };
    let Some(base_seq) = val.get("base_seq").and_then(Value::as_i64).filter(|&n| n >= 0) else {
        return bad_req("순번과 판 번호를 확인해 주세요.");
    };
    let Some(elements) = val.get("elements").and_then(Value::as_array) else {
        return bad_req("한 번에 1~200개 요소를 보내 주세요.");
    };
    if elements.is_empty() || elements.len() > 200 {
        return bad_req("한 번에 1~200개 요소를 보내 주세요.");
    }

    let perms = match load_user_permissions(state.db.pool(), &session.user.role).await {
        Ok(p) => p,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };
    let page = match resolve_work_project_page(&state, &ctx, &session.user, &perms, &id_str, true)
        .await
    {
        Ok(p) => p,
        Err(resp) => return resp,
    };

    let pool = state.db.pool();
    let mut tx = match pool.begin().await {
        Ok(t) => t,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    if sqlx::query("SELECT id FROM community.pages WHERE id = $1 FOR NO KEY UPDATE")
        .bind(page.id)
        .fetch_optional(&mut *tx)
        .await
        .is_err()
    {
        let _ = tx.rollback().await;
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    let page_fresh =
        match resolve_work_project_page(&state, &ctx, &session.user, &perms, &id_str, true).await {
            Ok(p) => p,
            Err(resp) => {
                let _ = tx.rollback().await;
                return resp;
            }
        };

    let Some(mut board) = load_board(&mut *tx, page_fresh.id, None, true)
        .await
        .ok()
        .flatten()
    else {
        let _ = tx.rollback().await;
        return json_err(StatusCode::CONFLICT, "판이 바뀌었습니다. 새로 열어 주세요.");
    };
    if board.public_id != expected {
        let _ = tx.rollback().await;
        return json_err(StatusCode::CONFLICT, "판이 바뀌었습니다. 새로 열어 주세요.");
    }
    if board.state != "open" {
        let _ = tx.rollback().await;
        return json_err(
            StatusCode::CONFLICT,
            "확정한 판은 고칠 수 없습니다. 새 판에서 이어 그려 주세요.",
        );
    }
    if base_seq > board.last_seq {
        let _ = tx.rollback().await;
        return json_err(StatusCode::CONFLICT, "그린 순번을 다시 확인해 주세요.");
    }

    let rate_ok: Option<i64> = match sqlx::query_scalar(
        "INSERT INTO community.whiteboard_presence (whiteboard_id, user_id, written_at) \
         VALUES ($1, $2, clock_timestamp()) \
         ON CONFLICT (whiteboard_id, user_id) DO UPDATE \
           SET written_at = EXCLUDED.written_at \
         WHERE community.whiteboard_presence.written_at IS NULL \
            OR community.whiteboard_presence.written_at < clock_timestamp() - interval '240 milliseconds' \
         RETURNING user_id",
    )
    .bind(board.id)
    .bind(session.user.id)
    .fetch_optional(&mut *tx)
    .await
    {
        Ok(r) => r,
        Err(_) => {
            let _ = tx.rollback().await;
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
        }
    };
    if rate_ok.is_none() {
        let _ = tx.rollback().await;
        return json_err(StatusCode::TOO_MANY_REQUESTS, "잠시 뒤 다시 저장해 주세요.");
    }

    #[derive(FromRow)]
    struct SizeRow {
        count: i64,
        bytes: i64,
    }
    let size = match sqlx::query_as::<_, SizeRow>(
        "SELECT count(*)::bigint AS count, COALESCE(sum(octet_length(data::text)), 0)::bigint AS bytes \
           FROM community.whiteboard_elements WHERE whiteboard_id = $1",
    )
    .bind(board.id)
    .fetch_one(&mut *tx)
    .await
    {
        Ok(s) => s,
        Err(_) => {
            let _ = tx.rollback().await;
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
        }
    };

    let mut count = size.count;
    let mut scene_bytes = size.bytes.max(0) as usize;
    let mut accepted = Vec::new();
    let mut rejected = Vec::new();

    for input in elements {
        let e = match validate_element(input) {
            Ok(el) => el,
            Err("element_too_large") => {
                let _ = tx.rollback().await;
                audit_community(
                    &state,
                    &ctx,
                    Some(&session.user),
                    "whiteboard.change",
                    Some("page"),
                    Some(page_fresh.id),
                    None,
                    "deny",
                    Some("refused"),
                    Some(&json!({ "cause": "element_too_large" })),
                    "회의 그림판 요소 크기 초과",
                )
                .await;
                return json_err(StatusCode::PAYLOAD_TOO_LARGE, "요소 크기를 줄여 주세요.");
            }
            Err(reason) => {
                let raw_id = input
                    .get("id")
                    .and_then(Value::as_str)
                    .map(|s| s.chars().take(64).collect::<String>())
                    .unwrap_or_default();
                rejected.push(json!({ "id": raw_id, "reason": reason }));
                continue;
            }
        };

        let el_id = e["id"].as_str().unwrap_or("");
        let el_type = e["type"].as_str().unwrap_or("");
        let el_version = e["version"].as_i64().unwrap_or(1) as i32;
        let el_nonce = e["versionNonce"].as_i64().unwrap_or(0);

        let old = match sqlx::query_as::<_, ExistingElementRow>(
            "SELECT type, version, version_nonce, data, updated_seq, octet_length(data::text)::bigint AS data_text_len \
               FROM community.whiteboard_elements \
              WHERE whiteboard_id = $1 AND element_id = $2",
        )
        .bind(board.id)
        .bind(el_id)
        .fetch_optional(&mut *tx)
        .await
        {
            Ok(o) => o,
            Err(_) => {
                let _ = tx.rollback().await;
                return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
            }
        };

        if let Some(ref prev) = old {
            if prev.el_type != el_type
                || prev.version > el_version
                || (prev.version == el_version && prev.version_nonce <= el_nonce)
            {
                if prev.el_type == el_type
                    && prev.version == el_version
                    && prev.version_nonce == el_nonce
                    && canonical_json(&prev.data) == canonical_json(&e)
                {
                    accepted.push(json!({
                        "id": el_id,
                        "seq": prev.updated_seq,
                        "element": prev.data,
                    }));
                } else {
                    rejected.push(json!({
                        "id": el_id,
                        "reason": "conflict",
                        "element": prev.data,
                    }));
                }
                continue;
            }
        } else if count >= MAX_ELEMENTS {
            rejected.push(json!({ "id": el_id, "reason": "element_limit" }));
            continue;
        }

        let old_len = old.as_ref().map_or(0usize, |o| o.data_text_len.max(0) as usize);
        let next_bytes = scene_bytes.saturating_sub(old_len) + canonical_json(&e).len() * 2;
        if next_bytes > MAX_SCENE_BYTES {
            rejected.push(json!({ "id": el_id, "reason": "scene_limit" }));
            continue;
        }

        if append_board_event(&mut tx, &mut board, &e, &session.user, old.is_none())
            .await
            .is_err()
        {
            let _ = tx.rollback().await;
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
        }
        if old.is_none() {
            count += 1;
        }
        scene_bytes = next_bytes;
        accepted.push(json!({
            "id": el_id,
            "seq": board.last_seq,
            "element": e,
        }));
    }

    if tx.commit().await.is_err() {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    (
        StatusCode::OK,
        Json(json!({
            "accepted": accepted,
            "rejected": rejected,
            "last_seq": board.last_seq,
        })),
    )
        .into_response()
}

/// Issues a short-lived HMAC-SHA256 WebSocket relay ticket (`POST /community/api/pages/{id}/whiteboard/ticket`)
/// compatible with `moa_server::whiteboard_relay::verify_ticket`.
pub async fn whiteboard_ticket(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(id_str): AxumPath<String>,
    body: Result<Json<Value>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.read",
        "POST /api/pages/{id}/whiteboard/ticket",
        false,
        true,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let Ok(Json(val)) = body else {
        return bad_req("문서 주소를 확인해 주세요.");
    };
    let Some(expected) = val
        .get("whiteboard_id")
        .and_then(Value::as_str)
        .and_then(parse_uuid_str)
    else {
        return bad_req("문서 주소를 확인해 주세요.");
    };

    let perms = match load_user_permissions(state.db.pool(), &session.user.role).await {
        Ok(p) => p,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };
    let page =
        match resolve_work_project_page(&state, &ctx, &session.user, &perms, &id_str, false).await
        {
            Ok(p) => p,
            Err(resp) => return resp,
        };

    let Some(board) = load_board(state.db.pool(), page.id, None, false)
        .await
        .ok()
        .flatten()
    else {
        return json_err(StatusCode::CONFLICT, "판을 다시 열어 주세요.");
    };
    if board.public_id != expected {
        return json_err(StatusCode::CONFLICT, "판을 다시 열어 주세요.");
    }

    let Some(secret) = state.config.whiteboard_relay_secret.as_deref() else {
        return json_err(
            StatusCode::SERVICE_UNAVAILABLE,
            "실시간 연결을 준비 중입니다. 그린 내용은 계속 저장됩니다.",
        );
    };
    if secret.len() < 32 {
        return json_err(
            StatusCode::SERVICE_UNAVAILABLE,
            "실시간 연결을 준비 중입니다. 그린 내용은 계속 저장됩니다.",
        );
    }

    let auth_u = to_auth_user(&session.user);
    let auth_row = to_auth_page_row(&page);
    let can_draw = board.state == "open"
        && can_community_write(&session.user.role)
        && decide_page_change(&auth_u, &auth_row, &perms).0;

    let display_raw = session
        .user
        .display_name
        .as_deref()
        .unwrap_or(&session.user.username);
    let name_clipped = truncate_utf8_bytes(display_raw, 100);
    let origin = state.config.app_url.trim_end_matches('/');
    let exp = Utc::now().timestamp() + 60;

    let payload = TicketPayload {
        v: 1,
        origin,
        exp,
        room: board.public_id.to_string(),
        uid: session.user.id,
        name: name_clipped,
        draw: can_draw,
        nonce: random_hex_token(16),
    };
    let Ok(payload_json) = serde_json::to_string(&payload) else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    };
    let encoded = URL_SAFE_NO_PAD.encode(payload_json.as_bytes());
    let Ok(mut mac) = HmacSha256::new_from_slice(secret.as_bytes()) else {
        return json_err(StatusCode::SERVICE_UNAVAILABLE, "실시간 연결을 준비 중입니다.");
    };
    mac.update(encoded.as_bytes());
    let signature = hex::encode(mac.finalize().into_bytes());

    (
        StatusCode::OK,
        Json(json!({
            "ticket": format!("{encoded}.{signature}"),
            "url": "/community/whiteboard-relay",
            "expires_in": 60,
        })),
    )
        .into_response()
}

/// Locks an open whiteboard with an immutable PNG snapshot (`POST /community/api/pages/{id}/whiteboard/confirm`).
pub async fn whiteboard_confirm(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(id_str): AxumPath<String>,
    mut multipart: Multipart,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.write",
        "POST /api/pages/{id}/whiteboard/confirm",
        false,
        true,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let mut whiteboard_id_raw: Option<String> = None;
    let mut last_seq_raw: Option<String> = None;
    let mut png_bytes: Option<Vec<u8>> = None;

    while let Ok(Some(field)) = multipart.next_field().await {
        match field.name() {
            Some("whiteboard_id") => {
                if let Ok(s) = field.text().await {
                    whiteboard_id_raw = Some(s);
                }
            }
            Some("last_seq") => {
                if let Ok(s) = field.text().await {
                    last_seq_raw = Some(s);
                }
            }
            Some("png") => {
                if png_bytes.is_some() {
                    return bad_req("PNG 또는 JPEG 그림 파일을 확인해 주세요.");
                }
                let Ok(bytes) = field.bytes().await else {
                    return bad_req("PNG 또는 JPEG 그림 파일을 확인해 주세요.");
                };
                if bytes.len() > MAX_PNG_UPLOAD_BYTES {
                    return json_err(StatusCode::PAYLOAD_TOO_LARGE, "그림은 10MB 이하로 올려 주세요.");
                }
                png_bytes = Some(bytes.to_vec());
            }
            _ => {}
        }
    }

    let Some(expected) = whiteboard_id_raw.as_deref().and_then(parse_uuid_str) else {
        return bad_req("문서 주소를 확인해 주세요.");
    };
    let Some(seq_str) = last_seq_raw.as_deref() else {
        return bad_req(MSG_BAD_REQUEST);
    };
    if seq_str.is_empty() || seq_str.len() > 15 || !seq_str.bytes().all(|b| b.is_ascii_digit()) {
        return bad_req(MSG_BAD_REQUEST);
    }
    let Ok(seq) = seq_str.parse::<i64>() else {
        return bad_req("순번과 판 번호를 확인해 주세요.");
    };
    let Some(bytes) = png_bytes else {
        return bad_req(MSG_BAD_REQUEST);
    };
    if bytes.is_empty() {
        return bad_req("PNG 또는 JPEG 그림 파일을 확인해 주세요.");
    }
    if bytes.len() > MAX_PNG_UPLOAD_BYTES {
        return json_err(StatusCode::PAYLOAD_TOO_LARGE, "그림은 10MB 이하로 올려 주세요.");
    }
    let Some((w, h)) = parse_png_dimensions(&bytes) else {
        return bad_req("PNG 또는 JPEG 그림 파일을 확인해 주세요.");
    };
    if w < 1 || h < 1 || w > 16_000 || h > 16_000 || (w as u64) * (h as u64) > 16_000_000 {
        return json_err(
            StatusCode::PAYLOAD_TOO_LARGE,
            "그림의 가로·세로 크기를 줄여 주세요.",
        );
    }

    let perms = match load_user_permissions(state.db.pool(), &session.user.role).await {
        Ok(p) => p,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };
    let page = match resolve_work_project_page(&state, &ctx, &session.user, &perms, &id_str, true)
        .await
    {
        Ok(p) => p,
        Err(resp) => return resp,
    };

    let pool = state.db.pool();
    let used_24h: i64 = sqlx::query_scalar(
        "SELECT (SELECT COALESCE(SUM(f.size_bytes), 0) FROM files f \
                  WHERE f.uploaded_by = $1 AND f.created_at > now() - interval '24 hours') \
              + (SELECT COALESCE(SUM(a.size_bytes), 0) FROM community.page_attachments a \
                  WHERE a.uploaded_by = $1 AND a.created_at > now() - interval '24 hours')",
    )
    .bind(session.user.id)
    .fetch_one(pool)
    .await
    .unwrap_or(0);
    if used_24h.saturating_add(bytes.len() as i64) > MAX_DAILY_QUOTA_BYTES {
        return json_err(
            StatusCode::TOO_MANY_REQUESTS,
            "오늘 올릴 수 있는 파일 용량을 넘었습니다.",
        );
    }

    let tmp_dir = tmp_dir_for(&state.config.storage_dir);
    if tokio::fs::create_dir_all(&tmp_dir).await.is_err() {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }
    let tmp_path = tmp_dir.join(format!("{}.png", Uuid::new_v4()));
    if tokio::fs::write(&tmp_path, &bytes).await.is_err() {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }
    let sensitive_map = scan_file_sensitive(&tmp_path, "png");
    let _ = tokio::fs::remove_file(&tmp_path).await;
    let sensitive_flags: Vec<String> = sensitive_map.keys().map(|s| (*s).to_string()).collect();
    let wide = is_attachment_wide(&page)
        || community_attachments_sensitive(pool, page.id)
            .await
            .unwrap_or(false);
    if !sensitive_flags.is_empty() && wide {
        return bad_req("가릴 내용이 있는지 그림을 확인해 주세요.");
    }

    let png_sha256 = {
        let mut hasher = Sha256::new();
        hasher.update(&bytes);
        hex::encode(hasher.finalize())
    };
    let stored_name = match new_stored_name("png") {
        Ok(s) => s,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };
    let att_root = state.config.storage_dir.join(ATTACHMENTS_AREA);
    if tokio::fs::create_dir_all(&att_root).await.is_err() {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }
    let Ok(dest_path) = storage_path_for(&att_root, &stored_name) else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    };
    if let Some(parent) = dest_path.parent() {
        if tokio::fs::create_dir_all(parent).await.is_err() {
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
        }
    }

    let mut tx = match pool.begin().await {
        Ok(t) => t,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    if sqlx::query("SELECT id FROM community.pages WHERE id = $1 FOR NO KEY UPDATE")
        .bind(page.id)
        .fetch_optional(&mut *tx)
        .await
        .is_err()
    {
        let _ = tx.rollback().await;
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    let page_fresh =
        match resolve_work_project_page(&state, &ctx, &session.user, &perms, &id_str, true).await {
            Ok(p) => p,
            Err(resp) => {
                let _ = tx.rollback().await;
                return resp;
            }
        };

    let Some(board) = load_board(&mut *tx, page_fresh.id, None, true)
        .await
        .ok()
        .flatten()
    else {
        let _ = tx.rollback().await;
        return json_err(StatusCode::CONFLICT, "판이 바뀌었습니다. 새로 열어 주세요.");
    };
    if board.public_id != expected {
        let _ = tx.rollback().await;
        return json_err(StatusCode::CONFLICT, "판이 바뀌었습니다. 새로 열어 주세요.");
    }
    if board.state != "open" || board.last_seq != seq {
        let _ = tx.rollback().await;
        return json_err(
            StatusCode::CONFLICT,
            "방금 누가 그렸어요. 최신 판을 확인한 뒤 다시 확정해 주세요.",
        );
    }

    let all_elements = match load_board_elements(&mut *tx, board.id).await {
        Ok(e) => e,
        Err(_) => {
            let _ = tx.rollback().await;
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
        }
    };
    let live_elements: Vec<Value> = all_elements
        .into_iter()
        .filter(|e| e.get("isDeleted").and_then(Value::as_bool) != Some(true))
        .collect();
    let live_count = live_elements.len() as i32;
    let scene = json!({
        "type": "excalidraw",
        "version": 2,
        "source": "moa",
        "elements": live_elements,
    });
    let scene_json = canonical_json(&scene);
    let scene_sha256 = sha256_hex(scene_json.as_bytes());

    let original_name = format!("회의 그림판 {}.png", board.version_no);
    let scan_status = initial_scan_status();
    let att_id: i64 = match sqlx::query_scalar(
        "INSERT INTO community.page_attachments \
             (page_id, uploaded_by, original_name, ext, mime, size_bytes, sha256, stored_name, scan_status, sensitive_flags) \
         VALUES ($1, $2, $3, 'png', 'image/png', $4, $5, $6, $7, $8) \
         RETURNING id",
    )
    .bind(page_fresh.id)
    .bind(session.user.id)
    .bind(&original_name)
    .bind(bytes.len() as i64)
    .bind(&png_sha256)
    .bind(&stored_name)
    .bind(scan_status)
    .bind(&sensitive_flags)
    .fetch_one(&mut *tx)
    .await
    {
        Ok(id) => id,
        Err(_) => {
            let _ = tx.rollback().await;
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
        }
    };

    if tokio::fs::write(&dest_path, &bytes).await.is_err() {
        let _ = tx.rollback().await;
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    let chain_head: String = sqlx::query_scalar(
        "SELECT hash FROM community.whiteboard_events WHERE whiteboard_id = $1 ORDER BY seq DESC LIMIT 1",
    )
    .bind(board.id)
    .fetch_optional(&mut *tx)
    .await
    .ok()
    .flatten()
    .unwrap_or_else(|| ZERO_HASH.to_string());

    if sqlx::query(
        "INSERT INTO community.whiteboard_snapshots \
             (whiteboard_id, scene, scene_sha256, png_attachment_id, png_sha256, element_count, last_seq, chain_head, locked_by) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
    )
    .bind(board.id)
    .bind(&scene)
    .bind(&scene_sha256)
    .bind(att_id)
    .bind(&png_sha256)
    .bind(live_count)
    .bind(seq)
    .bind(&chain_head)
    .bind(session.user.id)
    .execute(&mut *tx)
    .await
    .is_err()
    {
        let _ = tx.rollback().await;
        let _ = tokio::fs::remove_file(&dest_path).await;
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    if sqlx::query(
        "UPDATE community.whiteboards SET state = 'locked', locked_by = $1, locked_at = now() WHERE id = $2",
    )
    .bind(session.user.id)
    .bind(board.id)
    .execute(&mut *tx)
    .await
    .is_err()
    {
        let _ = tx.rollback().await;
        let _ = tokio::fs::remove_file(&dest_path).await;
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    if tx.commit().await.is_err() {
        let _ = tokio::fs::remove_file(&dest_path).await;
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    let auth_u = to_auth_user(&session.user);
    let auth_row = to_auth_page_row(&page_fresh);
    let granted_by = decide_attachment_upload(&auth_u, &auth_row, &perms).1;
    audit_community(
        &state,
        &ctx,
        Some(&session.user),
        "attachment.upload",
        Some("page_attachment"),
        Some(att_id),
        Some(&original_name),
        "allow",
        None,
        Some(&json!({
            "page_id": page_fresh.id,
            "page_title": target_title_30(&page_fresh.title),
            "granted_by": granted_by,
            "ext": "png",
            "mime": "image/png",
            "size_bytes": bytes.len(),
            "sha256": png_sha256,
            "scan_status": scan_status,
        })),
        "회의 그림판 PNG 저장",
    )
    .await;

    let mut confirm_detail = Map::new();
    confirm_detail.insert("scene_fp".to_string(), json!(scene_sha256));
    confirm_detail.insert("chain_tip".to_string(), json!(chain_head));
    audit_whiteboard(
        &state,
        &ctx,
        &session.user,
        "confirm",
        &page_fresh,
        &board,
        Some(confirm_detail),
    )
    .await;

    match read_whiteboard_payload(pool, &session.user, &perms, &page_fresh, &id_str, None).await {
        Ok(payload) => (StatusCode::OK, Json(payload)).into_response(),
        Err(_) => json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    }
}

/// Lists readable project whiteboards (`GET /community/api/work/whiteboards`).
pub async fn work_whiteboards_list(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.read",
        "GET /api/work/whiteboards",
        false,
        false,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let limit = match parse_query_int(&query, "limit", 30, 1, 100) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    let after_uuid = match query.get("after_id") {
        Some(raw) => match parse_uuid_str(raw) {
            Some(u) => u,
            None => return bad_req("문서 주소를 확인해 주세요."),
        },
        None => Uuid::nil(),
    };
    if let Some(kind) = query.get("kind") {
        if kind != "meeting" {
            return bad_req("판 유형을 확인해 주세요.");
        }
    }
    let project_uuid = match query.get("project_id") {
        Some(raw) => match parse_uuid_str(raw) {
            Some(u) => Some(u),
            None => return bad_req("문서 주소를 확인해 주세요."),
        },
        None => None,
    };

    let perms = match load_user_permissions(state.db.pool(), &session.user.role).await {
        Ok(p) => p,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let mut qb: QueryBuilder<'_, Postgres> = QueryBuilder::new(
        "SELECT p.public_id AS page_id, p.title, project.public_id AS project_id, \
                b.public_id AS id, b.kind, b.version_no, b.state, b.locked_at, \
                (SELECT count(*)::bigint FROM community.whiteboard_elements e \
                  WHERE e.whiteboard_id = b.id AND NOT e.is_deleted) AS element_count \
           FROM community.whiteboards b \
           JOIN community.pages p ON p.id = b.page_id \
           JOIN community.databases d ON d.id = p.database_id AND d.purpose = 'project' \
           JOIN community.pages project ON project.id = d.page_id \
           JOIN community.spaces s ON s.id = p.space_id \
           LEFT JOIN public.users owner ON owner.id = s.owner_user_id \
           LEFT JOIN community.spaces pb ON pb.id = p.published_board_id",
    );
    push_share_rank_join(&mut qb, effective_share_viewer_id(&session.user));
    qb.push(
        " WHERE p.deleted_at IS NULL AND p.visibility <> 'published' \
            AND s.is_active AND s.kind IN ('personal', 'team') \
            AND NOT EXISTS (SELECT 1 FROM community.whiteboards newer \
                             WHERE newer.page_id = b.page_id AND newer.version_no > b.version_no) \
            AND p.public_id > ",
    );
    qb.push_bind(after_uuid);
    qb.push(" AND ");
    community_search_pages_where(&mut qb, &session.user, &perms);
    if let Some(puuid) = project_uuid {
        qb.push(" AND project.public_id = ");
        qb.push_bind(puuid);
    }
    qb.push(" ORDER BY p.public_id LIMIT ");
    qb.push_bind(limit + 1);

    let mut rows = match qb
        .build_query_as::<WorkWhiteboardListRow>()
        .fetch_all(state.db.pool())
        .await
    {
        Ok(r) => r,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let has_more = rows.len() as i64 > limit;
    if has_more {
        rows.truncate(limit as usize);
    }
    let next_after_id = if has_more {
        rows.last().map(|r| r.page_id)
    } else {
        None
    };

    audit_community(
        &state,
        &ctx,
        Some(&session.user),
        "mcp.tool",
        Some("system"),
        None,
        Some("local_mcp"),
        "allow",
        None,
        Some(&json!({ "tool": "qaredi_list_whiteboards" })),
        "업무 그림판 목록 조회",
    )
    .await;

    (
        StatusCode::OK,
        Json(json!({ "items": rows, "next_after_id": next_after_id })),
    )
        .into_response()
}

/// Reads structured whiteboard graph, summary, and Mermaid (`GET /community/api/work/whiteboards/{id}`).
pub async fn work_whiteboard_read(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(id_str): AxumPath<String>,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.read",
        "GET /api/work/whiteboards/{id}",
        false,
        false,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let version_arg = match parse_optional_version(&query) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    let after = match parse_query_int(&query, "after", 0, 0, 5000) {
        Ok(v) => v as usize,
        Err(resp) => return resp,
    };

    let perms = match load_user_permissions(state.db.pool(), &session.user.role).await {
        Ok(p) => p,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };
    let page =
        match resolve_work_project_page(&state, &ctx, &session.user, &perms, &id_str, false).await
        {
            Ok(p) => p,
            Err(resp) => return resp,
        };

    let pool = state.db.pool();
    let version = match version_arg {
        Some(v) => Some(v),
        None => latest_locked_version(pool, page.id).await.ok().flatten(),
    };
    let Some(board) = load_board(pool, page.id, version, false)
        .await
        .ok()
        .flatten()
    else {
        return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND);
    };

    let Ok(payload) =
        read_whiteboard_payload(pool, &session.user, &perms, &page, &id_str, version).await
    else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    };
    let elements = payload
        .get("elements")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let graph = describe_graph(&elements);

    let author_rows = sqlx::query_as::<_, ElementAuthorRow>(
        "SELECT e.element_id, e.created_by, e.created_seq, e.updated_by, e.updated_seq, \
                COALESCE(c.display_name, c.username) AS created_name, \
                COALESCE(u.display_name, u.username) AS updated_name \
           FROM community.whiteboard_elements e \
           JOIN public.users c ON c.id = e.created_by \
           JOIN public.users u ON u.id = e.updated_by \
          WHERE e.whiteboard_id = $1 \
          ORDER BY e.created_seq",
    )
    .bind(board.id)
    .fetch_all(pool)
    .await
    .unwrap_or_default();
    let author_map: HashMap<String, ElementAuthorRow> = author_rows
        .into_iter()
        .map(|a| (a.element_id.clone(), a))
        .collect();

    let all_nodes = graph
        .get("nodes")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let total_nodes = all_nodes.len();
    let sliced_nodes: Vec<Value> = all_nodes
        .into_iter()
        .skip(after)
        .take(100)
        .map(|mut node| {
            let nid = node.get("id").and_then(Value::as_str).unwrap_or("");
            let author_val = author_map.get(nid).map(|a| {
                json!({
                    "element_id": a.element_id,
                    "created_by": a.created_by,
                    "created_seq": a.created_seq,
                    "updated_by": a.updated_by,
                    "updated_seq": a.updated_seq,
                    "created_name": a.created_name,
                    "updated_name": a.updated_name,
                })
            });
            if let Some(obj) = node.as_object_mut() {
                obj.insert("author".to_string(), author_val.unwrap_or(Value::Null));
            }
            node
        })
        .collect();
    let next = if after + 100 < total_nodes {
        Some(after + 100)
    } else {
        None
    };

    let participants = sqlx::query_as::<_, ParticipantRow>(
        "SELECT e.actor_id, COALESCE(u.display_name, u.username) AS name, count(*)::bigint AS events \
           FROM community.whiteboard_events e \
           JOIN public.users u ON u.id = e.actor_id \
          WHERE e.whiteboard_id = $1 \
          GROUP BY e.actor_id, u.display_name, u.username \
          ORDER BY e.actor_id",
    )
    .bind(board.id)
    .fetch_all(pool)
    .await
    .unwrap_or_default();

    let summary: String = graph
        .get("summary")
        .and_then(Value::as_str)
        .unwrap_or("")
        .chars()
        .take(32_000)
        .collect();
    let mermaid: String = graph
        .get("mermaid")
        .and_then(Value::as_str)
        .unwrap_or("")
        .chars()
        .take(32_000)
        .collect();

    audit_community(
        &state,
        &ctx,
        Some(&session.user),
        "mcp.tool",
        Some("system"),
        None,
        Some("local_mcp"),
        "allow",
        None,
        Some(&json!({ "tool": "qaredi_read_whiteboard" })),
        "업무 그림판 조회",
    )
    .await;

    (
        StatusCode::OK,
        Json(json!({
            "board": payload["board"],
            "page_id": id_str,
            "title": page.title,
            "doc_version": page.doc_version,
            "kind": "meeting",
            "nodes": sliced_nodes,
            "connections": graph["connections"],
            "frames": graph["frames"],
            "summary": summary,
            "mermaid": mermaid,
            "next": next,
            "participants": participants,
        })),
    )
        .into_response()
}

/// Returns the confirmed PNG snapshot preview (`GET /community/api/work/whiteboards/{id}/image`).
pub async fn work_whiteboard_image(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(id_str): AxumPath<String>,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.read",
        "GET /api/work/whiteboards/{id}/image",
        false,
        false,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let version_arg = match parse_optional_version(&query) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    let perms = match load_user_permissions(state.db.pool(), &session.user.role).await {
        Ok(p) => p,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };
    let page =
        match resolve_work_project_page(&state, &ctx, &session.user, &perms, &id_str, false).await
        {
            Ok(p) => p,
            Err(resp) => return resp,
        };

    let pool = state.db.pool();
    let version = match version_arg {
        Some(v) => Some(v),
        None => latest_locked_version(pool, page.id).await.ok().flatten(),
    };
    let Some(board) = load_board(pool, page.id, version, false)
        .await
        .ok()
        .flatten()
    else {
        return json_err(StatusCode::CONFLICT, "먼저 판을 확정해 주세요.");
    };
    if board.state != "locked" {
        return json_err(StatusCode::CONFLICT, "먼저 판을 확정해 주세요.");
    }

    let Some(att) = sqlx::query_as::<_, SnapshotPngAttachmentRow>(
        "SELECT a.public_id, a.page_id, a.stored_name, a.sha256, a.deleted_at, a.purged_at \
           FROM community.whiteboard_snapshots s \
           JOIN community.page_attachments a ON a.id = s.png_attachment_id \
          WHERE s.whiteboard_id = $1",
    )
    .bind(board.id)
    .fetch_optional(pool)
    .await
    .ok()
    .flatten() else {
        return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND);
    };

    let auth_u = to_auth_user(&session.user);
    let auth_row = to_auth_page_row(&page);
    if att.deleted_at.is_some()
        || att.purged_at.is_some()
        || !decide_attachment_read(&auth_u, &auth_row, att.page_id, &perms).0
    {
        return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND);
    }

    let att_root = state.config.storage_dir.join(ATTACHMENTS_AREA);
    let Ok(path) = storage_path_for(&att_root, &att.stored_name) else {
        return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND);
    };
    let Ok(bytes) = tokio::fs::read(&path).await else {
        return json_err(StatusCode::UNPROCESSABLE_ENTITY, "그림을 읽을 수 없습니다.");
    };
    let Some((w, h)) = parse_png_dimensions(&bytes) else {
        return json_err(StatusCode::UNPROCESSABLE_ENTITY, "그림 크기를 확인해 주세요.");
    };
    if w < 1 || h < 1 || w > 16_000 || h > 16_000 || (w as u64) * (h as u64) > 16_000_000 {
        return json_err(StatusCode::UNPROCESSABLE_ENTITY, "그림 크기를 확인해 주세요.");
    }
    if bytes.len() > MAX_PREVIEW_BYTES {
        return json_err(
            StatusCode::UNPROCESSABLE_ENTITY,
            "그림 미리보기 크기를 줄여 주세요.",
        );
    }

    audit_community(
        &state,
        &ctx,
        Some(&session.user),
        "mcp.tool",
        Some("system"),
        None,
        Some("local_mcp"),
        "allow",
        None,
        Some(&json!({ "tool": "qaredi_read_whiteboard_image", "attachment": att.public_id })),
        "업무 그림판 그림 조회",
    )
    .await;

    (
        StatusCode::OK,
        Json(json!({
            "mime_type": "image/png",
            "data": STANDARD.encode(&bytes),
            "width": w,
            "height": h,
            "reference_only": true,
            "version_no": board.version_no,
            "original_sha256": att.sha256,
        })),
    )
        .into_response()
}

/// Lists whiteboard drawing events without full geometry (`GET /community/api/work/whiteboards/{id}/events`).
pub async fn work_whiteboard_events(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(id_str): AxumPath<String>,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.read",
        "GET /api/work/whiteboards/{id}/events",
        false,
        false,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let version_arg = match parse_optional_version(&query) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    let after = match parse_query_int(&query, "after_seq", 0, 0, 2_147_483_646) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    let limit = match parse_query_int(&query, "limit", 100, 1, 500) {
        Ok(v) => v,
        Err(resp) => return resp,
    };

    let perms = match load_user_permissions(state.db.pool(), &session.user.role).await {
        Ok(p) => p,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };
    let page =
        match resolve_work_project_page(&state, &ctx, &session.user, &perms, &id_str, false).await
        {
            Ok(p) => p,
            Err(resp) => return resp,
        };

    let pool = state.db.pool();
    let version = match version_arg {
        Some(v) => Some(v),
        None => latest_locked_version(pool, page.id).await.ok().flatten(),
    };
    let result = match fetch_board_events(pool, page.id, version, after, limit, false).await {
        Ok(Some(v)) => v,
        Ok(None) => return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND),
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    audit_community(
        &state,
        &ctx,
        Some(&session.user),
        "mcp.tool",
        Some("system"),
        None,
        Some("local_mcp"),
        "allow",
        None,
        Some(&json!({ "tool": "qaredi_read_whiteboard_events" })),
        "업무 그림판 기록 조회",
    )
    .await;

    (StatusCode::OK, Json(result)).into_response()
}

fn deterministic_minutes_block_id(page_id_str: &str, suffix: &str) -> String {
    let h = sha256_hex(format!("whiteboard-minutes:{page_id_str}:{suffix}").as_bytes());
    format!(
        "{}-{}-4{}-a{}-{}",
        &h[0..8],
        &h[8..12],
        &h[13..16],
        &h[17..20],
        &h[20..32]
    )
}

fn make_minutes_block(
    page_id_str: &str,
    key: &str,
    btype: &str,
    text: &str,
    extra: Option<(&str, Value)>,
) -> Value {
    let mut map = Map::new();
    map.insert(
        "id".to_string(),
        Value::String(deterministic_minutes_block_id(page_id_str, key)),
    );
    map.insert("type".to_string(), Value::String(btype.to_string()));
    map.insert(
        "text".to_string(),
        json!([{ "t": text, "m": [] }]),
    );
    if let Some((ek, ev)) = extra {
        map.insert(ek.to_string(), ev);
    }
    Value::Object(map)
}

/// Saves deterministic, idempotent meeting minutes onto the project task page
/// (`POST /community/api/work/whiteboards/{id}/minutes`).
pub async fn work_whiteboard_minutes(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(id_str): AxumPath<String>,
    body: Result<Json<Value>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.write",
        "POST /api/work/whiteboards/{id}/minutes",
        false,
        true,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let Ok(Json(val)) = body else {
        return bad_req(MSG_BAD_REQUEST);
    };
    let Some(obj) = val.as_object() else {
        return bad_req(MSG_BAD_REQUEST);
    };

    let Some(wb_version) = obj
        .get("whiteboard_version")
        .and_then(Value::as_i64)
        .filter(|&v| (1..=2_147_483_646).contains(&v))
    else {
        return bad_req("순번과 판 번호를 확인해 주세요.");
    };
    let wb_version_i32 = wb_version as i32;

    let Some(doc_version) = obj
        .get("doc_version")
        .and_then(Value::as_i64)
        .filter(|&v| (1..=2_147_483_646).contains(&v))
    else {
        return bad_req("순번과 판 번호를 확인해 주세요.");
    };
    let doc_version_i32 = doc_version as i32;

    let Some(request_id) = obj
        .get("request_id")
        .and_then(Value::as_str)
        .and_then(parse_uuid_str)
    else {
        return bad_req("문서 주소를 확인해 주세요.");
    };

    let Some(minutes_val) = obj.get("minutes") else {
        return bad_req("회의록은 요약·안건·논의·결정·할 일·다음 회의로 보내 주세요.");
    };
    let Some(minutes_map) = minutes_val.as_object() else {
        return bad_req("회의록은 요약·안건·논의·결정·할 일·다음 회의로 보내 주세요.");
    };
    const MINUTES_SECTIONS: &[(&str, &str)] = &[
        ("summary", "회의 정보"),
        ("agenda", "안건"),
        ("discussion", "논의 내용"),
        ("decisions", "결정 사항"),
        ("actions", "할 일"),
        ("next_meeting", "다음 회의"),
    ];
    if !minutes_map
        .keys()
        .all(|k| MINUTES_SECTIONS.iter().any(|(sk, _)| sk == k))
    {
        return bad_req("회의록은 요약·안건·논의·결정·할 일·다음 회의로 보내 주세요.");
    }

    let fingerprint = sha256_hex(
        canonical_json(&json!({
            "page": id_str,
            "version": wb_version_i32,
            "minutes": minutes_val,
        }))
        .as_bytes(),
    );

    let perms = match load_user_permissions(state.db.pool(), &session.user.role).await {
        Ok(p) => p,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };
    let page = match resolve_work_project_page(&state, &ctx, &session.user, &perms, &id_str, true)
        .await
    {
        Ok(p) => p,
        Err(resp) => return resp,
    };

    let pool = state.db.pool();
    let mut tx = match pool.begin().await {
        Ok(t) => t,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    if sqlx::query("SELECT id FROM community.pages WHERE id = $1 FOR NO KEY UPDATE")
        .bind(page.id)
        .fetch_optional(&mut *tx)
        .await
        .is_err()
    {
        let _ = tx.rollback().await;
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    let page_fresh =
        match resolve_work_project_page(&state, &ctx, &session.user, &perms, &id_str, true).await {
            Ok(p) => p,
            Err(resp) => {
                let _ = tx.rollback().await;
                return resp;
            }
        };

    let Some(board) = load_board(&mut *tx, page_fresh.id, Some(wb_version_i32), true)
        .await
        .ok()
        .flatten()
    else {
        let _ = tx.rollback().await;
        return json_err(StatusCode::CONFLICT, "확정한 판에만 회의록을 저장할 수 있습니다.");
    };
    if board.state != "locked" {
        let _ = tx.rollback().await;
        return json_err(StatusCode::CONFLICT, "확정한 판에만 회의록을 저장할 수 있습니다.");
    }

    let prior = sqlx::query_as::<_, MinutesRequestRow>(
        "SELECT whiteboard_id, actor_id, body_sha256, doc_version \
           FROM community.whiteboard_minutes_requests WHERE request_id = $1",
    )
    .bind(request_id)
    .fetch_optional(&mut *tx)
    .await;
    match prior {
        Ok(Some(p)) => {
            if p.actor_id != session.user.id
                || p.whiteboard_id != board.id
                || !constant_time_eq(&p.body_sha256, &fingerprint)
            {
                let _ = tx.rollback().await;
                return json_err(StatusCode::CONFLICT, "이미 사용한 요청 번호입니다.");
            }
            if tx.commit().await.is_err() {
                return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
            }
            audit_community(
                &state,
                &ctx,
                Some(&session.user),
                "mcp.tool",
                Some("system"),
                None,
                Some("local_mcp"),
                "allow",
                None,
                Some(&json!({ "tool": "qaredi_save_meeting_minutes" })),
                "업무 그림판 회의록 멱등 재응답",
            )
            .await;
            return (
                StatusCode::OK,
                Json(json!({ "doc_version": p.doc_version, "saved": false })),
            )
                .into_response();
        }
        Ok(None) => {}
        Err(_) => {
            let _ = tx.rollback().await;
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
        }
    }

    if page_fresh.doc_version != doc_version_i32 {
        let _ = tx.rollback().await;
        return json_err(
            StatusCode::CONFLICT,
            "문서가 바뀌었습니다. 다시 읽고 저장해 주세요.",
        );
    }

    let seq_actors = sqlx::query_as::<_, SeqActorRow>(
        "SELECT e.seq, COALESCE(u.display_name, u.username) AS name \
           FROM community.whiteboard_events e \
           JOIN public.users u ON u.id = e.actor_id \
          WHERE e.whiteboard_id = $1",
    )
    .bind(board.id)
    .fetch_all(&mut *tx)
    .await
    .unwrap_or_default();
    let actor_names: HashMap<i64, String> =
        seq_actors.into_iter().map(|r| (r.seq, r.name)).collect();

    let writer_name = session
        .user
        .display_name
        .as_deref()
        .unwrap_or(&session.user.username);
    let credit = format!(
        "Claude가 씀 · 저장한 사람 {writer_name} · 판 {wb_version_i32} · {} UTC",
        Utc::now().format("%Y-%m-%d %H:%M:%S")
    );
    let mut new_blocks = vec![make_minutes_block(&id_str, "credit", "paragraph", &credit, None)];

    let mut total_items = 0usize;
    for &(sec_key, sec_label) in MINUTES_SECTIONS {
        let raw_items = match minutes_map.get(sec_key) {
            None => Vec::new(),
            Some(Value::String(s)) => vec![json!({ "text": s, "refs": [] })],
            Some(Value::Array(arr)) => arr.clone(),
            Some(_) => {
                let _ = tx.rollback().await;
                return bad_req("회의록 항목 수를 줄여 주세요.");
            }
        };
        if raw_items.len() > 30 {
            let _ = tx.rollback().await;
            return bad_req("회의록 항목 수를 줄여 주세요.");
        }
        new_blocks.push(make_minutes_block(
            &id_str,
            &format!("{sec_key}-heading"),
            "heading",
            sec_label,
            Some(("level", json!(2))),
        ));

        for (idx, item) in raw_items.iter().enumerate() {
            let Some(iobj) = item.as_object() else {
                let _ = tx.rollback().await;
                return bad_req("회의록은 평문과 근거 순번만 넣어 주세요.");
            };
            if !iobj
                .keys()
                .all(|k| matches!(k.as_str(), "text" | "refs" | "assignee" | "due"))
            {
                let _ = tx.rollback().await;
                return bad_req("회의록은 평문과 근거 순번만 넣어 주세요.");
            }
            let Some(item_text) = iobj.get("text").and_then(Value::as_str) else {
                let _ = tx.rollback().await;
                return bad_req("회의록은 평문과 근거 순번만 넣어 주세요.");
            };
            if item_text.chars().count() > 2000
                || item_text
                    .chars()
                    .any(|c| c.is_control() && c != '\n' && c != '\t')
            {
                let _ = tx.rollback().await;
                return bad_req("회의록은 평문과 근거 순번만 넣어 주세요.");
            }
            let refs_arr = match iobj.get("refs") {
                None => Vec::new(),
                Some(Value::Array(arr)) if arr.len() <= 50 => arr.clone(),
                Some(_) => {
                    let _ = tx.rollback().await;
                    return bad_req("회의록은 평문과 근거 순번만 넣어 주세요.");
                }
            };
            total_items += 1;
            if total_items > 70 {
                let _ = tx.rollback().await;
                return bad_req("회의록을 70개 항목 이내로 줄여 주세요.");
            }

            let mut citations = Vec::new();
            for r in &refs_arr {
                let Some(seq_num) = r.as_i64() else {
                    let _ = tx.rollback().await;
                    return bad_req("이 판에 없는 근거 순번입니다.");
                };
                let Some(aname) = actor_names.get(&seq_num) else {
                    let _ = tx.rollback().await;
                    return bad_req("이 판에 없는 근거 순번입니다.");
                };
                citations.push(format!("#{seq_num} {aname}"));
            }

            let mut line = if citations.is_empty() {
                item_text.to_string()
            } else {
                format!("{item_text} ({})", citations.join(", "))
            };
            for (field, prefix) in [("assignee", "담당"), ("due", "기한")] {
                if let Some(fv) = iobj.get(field) {
                    if !fv.is_null() {
                        let Some(fs) = fv.as_str() else {
                            let _ = tx.rollback().await;
                            return bad_req("담당·기한을 확인해 주세요.");
                        };
                        if fs.chars().count() > 100 || fs.chars().any(char::is_control) {
                            let _ = tx.rollback().await;
                            return bad_req("담당·기한을 확인해 주세요.");
                        }
                        let _ = write!(line, " · {prefix} {fs}");
                    }
                }
            }

            let (btype, extra) = if sec_key == "actions" {
                ("to_do", Some(("checked", json!(false))))
            } else {
                ("paragraph", None)
            };
            new_blocks.push(make_minutes_block(
                &id_str,
                &format!("{sec_key}-{idx}"),
                btype,
                &line,
                extra,
            ));
        }
    }

    let Some(snap) = sqlx::query_as::<_, SnapshotEvidenceRow>(
        "SELECT s.scene, s.scene_sha256, s.chain_head, a.public_id AS png_id \
           FROM community.whiteboard_snapshots s \
           JOIN community.page_attachments a ON a.id = s.png_attachment_id \
          WHERE s.whiteboard_id = $1",
    )
    .bind(board.id)
    .fetch_optional(&mut *tx)
    .await
    .ok()
    .flatten() else {
        let _ = tx.rollback().await;
        return json_err(StatusCode::CONFLICT, "확정한 판에만 회의록을 저장할 수 있습니다.");
    };

    let snap_elements = snap
        .scene
        .get("elements")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let snap_graph = describe_graph(&snap_elements);
    let snap_summary_raw = snap_graph
        .get("summary")
        .and_then(Value::as_str)
        .unwrap_or("");
    let snap_summary: String = if snap_summary_raw.is_empty() {
        "글이 없는 그림판".to_string()
    } else {
        snap_summary_raw.chars().take(2000).collect()
    };
    let snap_mermaid: String = snap_graph
        .get("mermaid")
        .and_then(Value::as_str)
        .unwrap_or("")
        .chars()
        .take(8000)
        .collect();

    new_blocks.push(make_minutes_block(
        &id_str,
        "evidence-heading",
        "heading",
        "회의 그림판 근거",
        Some(("level", json!(2))),
    ));
    new_blocks.push(json!({
        "id": deterministic_minutes_block_id(&id_str, "evidence-image"),
        "type": "image",
        "width": "normal",
        "file_ref": format!("att:{}", snap.png_id),
    }));
    new_blocks.push(make_minutes_block(
        &id_str,
        "evidence-fp",
        "paragraph",
        &format!(
            "판 {wb_version_i32} · 원본 지문 {} · 기록 지문 {}",
            snap.scene_sha256, snap.chain_head
        ),
        None,
    ));
    new_blocks.push(make_minutes_block(
        &id_str,
        "evidence-summary",
        "paragraph",
        &snap_summary,
        None,
    ));
    new_blocks.push(json!({
        "id": deterministic_minutes_block_id(&id_str, "evidence-mermaid"),
        "type": "code",
        "language": "mermaid",
        "code": snap_mermaid,
    }));

    let mut managed_ids: HashSet<String> = [
        "credit",
        "evidence-heading",
        "evidence-image",
        "evidence-fp",
        "evidence-summary",
        "evidence-mermaid",
    ]
    .iter()
    .map(|k| deterministic_minutes_block_id(&id_str, k))
    .collect();
    for &(sec_key, _) in MINUTES_SECTIONS {
        managed_ids.insert(deterministic_minutes_block_id(
            &id_str,
            &format!("{sec_key}-heading"),
        ));
        for i in 0..30 {
            managed_ids.insert(deterministic_minutes_block_id(
                &id_str,
                &format!("{sec_key}-{i}"),
            ));
        }
    }

    let mut doc_obj = page_fresh
        .doc
        .clone()
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_else(|| {
            let mut m = Map::new();
            m.insert("schema".to_string(), json!(1));
            m.insert("blocks".to_string(), json!([]));
            m
        });
    let mut blocks = doc_obj
        .get("blocks")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    blocks.retain(|b| {
        b.get("id")
            .and_then(Value::as_str)
            .is_none_or(|bid| !managed_ids.contains(bid))
    });
    blocks.extend(new_blocks);
    doc_obj.insert("blocks".to_string(), Value::Array(blocks));
    let next_doc = Value::Object(doc_obj);

    let saved = match community_save_doc_in_tx(
        pool,
        &mut tx,
        page_fresh.id,
        &session.user,
        SaveDocInput {
            title: None,
            doc: Some(next_doc),
            doc_version: doc_version_i32,
        },
        SaveDocOptions {
            force_snapshot: true,
            summary: None,
        },
    )
    .await
    {
        Ok(res) => res,
        Err(err) => {
            let _ = tx.rollback().await;
            return err.into_response();
        }
    };

    if sqlx::query(
        "INSERT INTO community.whiteboard_minutes_requests \
             (request_id, whiteboard_id, actor_id, body_sha256, doc_version) \
         VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(request_id)
    .bind(board.id)
    .bind(session.user.id)
    .bind(&fingerprint)
    .bind(saved.doc_version)
    .execute(&mut *tx)
    .await
    .is_err()
    {
        let _ = tx.rollback().await;
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    if tx.commit().await.is_err() {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    audit_whiteboard(
        &state,
        &ctx,
        &session.user,
        "minutes.save",
        &page_fresh,
        &board,
        None,
    )
    .await;
    audit_community(
        &state,
        &ctx,
        Some(&session.user),
        "mcp.tool",
        Some("system"),
        None,
        Some("local_mcp"),
        "allow",
        None,
        Some(&json!({ "tool": "qaredi_save_meeting_minutes" })),
        "업무 그림판 회의록 저장",
    )
    .await;

    (
        StatusCode::OK,
        Json(json!({ "doc_version": saved.doc_version, "saved": true })),
    )
        .into_response()
}

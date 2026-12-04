use std::collections::{HashMap, HashSet};

use axum::extract::{Extension, Path as AxumPath, Query, State};
use axum::http::header::{COOKIE, SET_COOKIE};
use axum::http::{HeaderMap, HeaderValue, StatusCode, Uri};
use axum::response::{IntoResponse, Json, Response};
use chrono::{DateTime, FixedOffset, NaiveDate, NaiveDateTime, TimeZone, Utc};
use moa_core::authz::{can_community_write, product_authz, uploadable_levels};
use moa_core::security::{
    verify_argon2id_password, LEGACY_COOKIE_NAME, MAX_PASSWORD_BYTES, REAUTH_MINUTES,
};
use moa_core::totp;
use moa_db::audit::AuditInput;
use moa_db::p3::{ProductSpaceError, ProductSpaceItemRow, ProductSpaceRow};
use moa_db::Database;
use rand::rngs::OsRng;
use rand::RngCore;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::files_handlers::{load_user_perms, serve_file_download_for_user};
use crate::middleware::{
    check_consent_gate, check_forced_gate, parse_design_prefs, redirect_found,
    require_gated_api_session, resolve_session_with_ip, RequestContext,
};
use crate::router::{no_store_html, to_page_user, AppState};
use moa_web::p3_pages::{render_launcher_page, render_space_page, LauncherRenderCtx};

const SPACE_KINDS: [&str; 5] = ["notice", "task", "event", "file", "story"];
const SHORTCUT_IDS: [&str; 10] = [
    "spaces",
    "work",
    "tasks",
    "library",
    "erp",
    "story",
    "messages",
    "assistant",
    "account",
    "fpa",
];

fn ps_error(err: ProductSpaceError, reason_override: Option<&str>) -> Response {
    match err {
        ProductSpaceError::Forbidden => {
            (StatusCode::FORBIDDEN, Json(json!({ "error": "권한이 없습니다" }))).into_response()
        }
        ProductSpaceError::NotFound => {
            (StatusCode::NOT_FOUND, Json(json!({ "error": "찾을 수 없습니다" }))).into_response()
        }
        ProductSpaceError::Conflict(r) => {
            let reason = reason_override.unwrap_or(r);
            let msg = if reason == "last_owner" {
                "마지막 소유자는 나갈 수 없습니다. 소유권을 먼저 이전하세요."
            } else {
                "다른 변경이 저장되었습니다. 새로 불러온 뒤 다시 저장하세요."
            };
            let mut body = json!({ "error": msg });
            if !reason.is_empty() {
                body.as_object_mut()
                    .unwrap()
                    .insert("reason".to_string(), json!(reason));
            }
            (StatusCode::CONFLICT, Json(body)).into_response()
        }
        ProductSpaceError::TooMany(r) => {
            let mut body = json!({ "error": "잠시 후 다시 시도하세요." });
            if !r.is_empty() {
                body.as_object_mut()
                    .unwrap()
                    .insert("reason".to_string(), json!(r));
            }
            (StatusCode::TOO_MANY_REQUESTS, Json(body)).into_response()
        }
        ProductSpaceError::BadRequest(r) => {
            let mut body = json!({ "error": "요청 값이 올바르지 않습니다" });
            if !r.is_empty() {
                body.as_object_mut()
                    .unwrap()
                    .insert("reason".to_string(), json!(r));
            }
            (StatusCode::BAD_REQUEST, Json(body)).into_response()
        }
    }
}

fn cookie_value(headers: &HeaderMap, name: &str) -> Option<String> {
    let raw = headers.get(COOKIE)?.to_str().ok()?;
    raw.split(';').find_map(|pair| {
        let (k, v) = pair.trim().split_once('=')?;
        (k.trim() == name).then(|| v.trim().to_string())
    })
}

pub async fn launcher_page(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let sess_opt = resolve_session_with_ip(&state, &headers, ctx.client_ip.as_deref()).await;
    let prefs = parse_design_prefs(
        &headers,
        sess_opt.as_ref().is_some_and(|s| s.user.high_contrast),
    );
    let home_tasks_open = cookie_value(&headers, "qaredi_home_tasks").as_deref() == Some("open");

    let mut page_user_owned = None;
    let mut acting = false;
    let mut consent_pending = false;
    let mut resume_journey: Option<String> = None;
    let mut can_upload_any = false;

    if let Some(ref sess) = sess_opt {
        acting = sess.acting;
        let meta = moa_web::assets::load_legal_docs_config(&state.config.repo_root);
        consent_pending = state
            .db
            .needs_consent(sess.user.id, &meta.versions)
            .await
            .unwrap_or(false);
        page_user_owned = Some((to_page_user(&sess.user), sess.user.id));

        if !consent_pending {
            let perms = load_user_perms(&state, &sess.user.role).await.unwrap_or_default();
            can_upload_any = !uploadable_levels(&perms).is_empty();
            if state.db.guide_journey_ready().await {
                if let Some(j) = state.db.guide_journey_resume(sess.user.id).await {
                    let can_write = can_community_write(&sess.user.role);
                    let allowed = match j.as_str() {
                        "task-add" | "minutes-write" => can_write,
                        "file-share" => can_upload_any,
                        "notice-post" => can_write && moa_core::authz::can_admin(&sess.user.role),
                        "message-send" => can_write && !sess.acting,
                        "invite-colleague" => moa_core::authz::can_manage_users(&sess.user.role),
                        _ => false,
                    };
                    if allowed {
                        resume_journey = Some(j);
                    }
                }
            }
        }
    }

    let html = render_launcher_page(
        &state.config.public_assets_dir,
        &state.config.repo_root,
        &prefs,
        &LauncherRenderCtx {
            user: page_user_owned.as_ref().map(|(u, id)| (u, *id)),
            acting,
            consent_pending,
            home_tasks_open,
            resume_journey: resume_journey.as_deref(),
            can_upload_any,
        },
    );

    let mut res = no_store_html(StatusCode::OK, html);
    if state.config.is_https() && cookie_value(&headers, LEGACY_COOKIE_NAME).is_some() {
        let drop_hdr = format!("{LEGACY_COOKIE_NAME}=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0");
        if let Ok(hv) = HeaderValue::from_str(&drop_hdr) {
            res.headers_mut().append(SET_COOKIE, hv);
        }
    }
    res
}

pub async fn spaces_page(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    uri: Uri,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let Some(sess) = resolve_session_with_ip(&state, &headers, ctx.client_ip.as_deref()).await else {
        return redirect_found("/tbox/login?to=%2Ftbox%2Fspaces");
    };
    if let Some(blocked) = check_forced_gate(&state, &ctx, &sess, "GET /spaces", true, false).await {
        return blocked;
    }
    if let Some(blocked) = check_consent_gate(
        &state,
        &ctx,
        &sess,
        "GET /spaces",
        true,
        uri.path_and_query().map(|pq| pq.as_str()),
    )
    .await
    {
        return blocked;
    }
    if !q.contains_key("space") {
        return redirect_found("/community/cafe");
    }
    let prefs = parse_design_prefs(&headers, sess.user.high_contrast);
    no_store_html(
        StatusCode::OK,
        render_space_page(&state.config.public_assets_dir, &prefs, sess.user.high_contrast),
    )
}

fn serialize_space(user_role: &str, acting: bool, s: &ProductSpaceRow) -> Value {
    json!({
        "id": s.id,
        "name": s.name,
        "kind": s.kind,
        "status": s.status,
        "role": s.role,
        "created_at": s.created_at.to_rfc3339(),
        "can_manage": product_authz::manage(user_role, acting, &s.status, s.member_active, &s.role),
        "can_edit_home": product_authz::edit_home(user_role, acting, &s.status, s.member_active, &s.role),
        "can_write": product_authz::write(user_role, acting, &s.status, s.member_active, &s.role),
        "can_restore": product_authz::owner(user_role, acting, s.member_active, &s.role),
        "can_transfer": product_authz::owner(user_role, acting, s.member_active, &s.role),
    })
}

fn serialize_space_item(user_id: i64, user_role: &str, acting: bool, i: &ProductSpaceItemRow) -> Value {
    let edit = product_authz::edit_item(
        user_id,
        user_role,
        acting,
        &i.space_status,
        i.member_active,
        &i.role,
        &i.kind,
        i.created_by,
    );
    json!({
        "id": i.id,
        "space_id": i.space_id,
        "space_name": i.space_name,
        "kind": i.kind,
        "title": i.title,
        "body": i.body,
        "status": i.status,
        "assignee_id": i.assignee_id,
        "due_at": i.due_at.map(|d| d.to_rfc3339()),
        "starts_at": i.starts_at.map(|d| d.to_rfc3339()),
        "ends_at": i.ends_at.map(|d| d.to_rfc3339()),
        "file_id": i.file_id,
        "revision": i.revision,
        "created_by": i.created_by,
        "created_at": i.created_at.to_rfc3339(),
        "updated_at": i.updated_at.to_rfc3339(),
        "can_edit": edit,
        "can_delete": edit,
        "download_url": if i.kind == "file" {
            Value::String(format!("/tbox/api/product-spaces/{}/items/{}/download", i.space_id, i.id))
        } else {
            Value::Null
        },
    })
}

fn default_widget_layout(space: Option<(Uuid, &str)>, shared: bool) -> Value {
    let types: Vec<&str> = if shared {
        let kind = space.map(|(_, k)| k).unwrap_or("company");
        if kind == "group" {
            vec!["space_event", "space_task", "space_notice", "space_story", "space_file"]
        } else {
            vec!["space_notice", "space_task", "space_file", "space_event", "space_story"]
        }
    } else {
        vec!["recent", "favorites", "briefing"]
    };

    let mut rows: Vec<(i64, i64)> = Vec::new();
    let mut mobile_y: i64 = 0;
    let mut entries: Vec<(Value, usize)> = Vec::new();

    for t in types {
        let id_num = match t {
            "recent" => 1,
            "favorites" => 2,
            "briefing" => 3,
            "space_task" => 4,
            "space_notice" => 5,
            "space_event" => 6,
            "space_file" => 7,
            "space_story" => 8,
            _ => 9,
        };
        let size = if matches!(t, "favorites" | "briefing" | "space_notice" | "space_file") {
            "s"
        } else {
            "m"
        };
        let (width, height) = if size == "s" { (300i64, 220i64) } else { (480i64, 420i64) };
        let row_idx = rows
            .iter()
            .position(|(next_x, _)| *next_x + width <= 1200)
            .unwrap_or(rows.len());
        if row_idx == rows.len() {
            rows.push((0, 0));
        }
        let x = rows[row_idx].0;
        let source = if t.starts_with("space_") {
            json!({
                "space_id": space.map(|(id, _)| id.to_string()).unwrap_or_default(),
                "scope": "all",
            })
        } else if matches!(t, "recent" | "favorites") {
            json!({ "kind": "all" })
        } else {
            json!({})
        };
        let w = json!({
            "id": format!("widget-00000000-0000-4000-8000-{id_num:012}"),
            "type": t,
            "source": source,
            "visible": true,
            "locked": false,
            "desktop": { "x": x, "y": 0, "w": width, "h": height, "size": size },
            "mobile": { "x": 0, "y": mobile_y, "w": 360, "h": height, "size": size },
        });
        rows[row_idx].0 += width + 24;
        if height > rows[row_idx].1 {
            rows[row_idx].1 = height;
        }
        mobile_y += height + 16;
        entries.push((w, row_idx));
    }

    let mut row_tops = Vec::with_capacity(rows.len());
    let mut top = 0i64;
    for (_, h) in &rows {
        row_tops.push(top);
        top += h + 24;
    }
    let widgets: Vec<Value> = entries
        .into_iter()
        .map(|(mut w, ridx)| {
            w["desktop"]["y"] = json!(row_tops[ridx]);
            w
        })
        .collect();

    json!({
        "version": 3,
        "widgets": widgets,
        "source": "all",
        "view": "recent",
        "guide": "pending",
    })
}

fn validate_text(v: Option<&Value>, max: usize, allow_empty: bool) -> Result<String, ProductSpaceError> {
    let Some(s) = v.and_then(Value::as_str) else {
        return Err(ProductSpaceError::BadRequest(""));
    };
    if s.contains('\0') || s.chars().count() > max || (!allow_empty && s.trim().is_empty()) {
        return Err(ProductSpaceError::BadRequest(""));
    }
    Ok(if allow_empty {
        s.to_string()
    } else {
        s.trim().to_string()
    })
}

fn parse_uuid_v4(s: &str) -> Result<Uuid, ProductSpaceError> {
    let Ok(u) = Uuid::parse_str(s) else {
        return Err(ProductSpaceError::NotFound);
    };
    if u.get_version_num() != 4 {
        return Err(ProductSpaceError::NotFound);
    }
    Ok(u)
}

fn parse_geometry(
    val: &Value,
    width: i64,
    min_width: i64,
    sized: bool,
) -> Result<(i64, i64, i64, i64), ProductSpaceError> {
    let Some(obj) = val.as_object() else {
        return Err(ProductSpaceError::BadRequest(""));
    };
    let expected_len = if sized { 5 } else { 4 };
    if obj.len() != expected_len {
        return Err(ProductSpaceError::BadRequest(""));
    }
    for k in obj.keys() {
        let allowed = if sized {
            matches!(k.as_str(), "x" | "y" | "w" | "h" | "size")
        } else {
            matches!(k.as_str(), "x" | "y" | "w" | "h")
        };
        if !allowed {
            return Err(ProductSpaceError::BadRequest(""));
        }
    }
    if sized {
        if !matches!(obj.get("size").and_then(Value::as_str), Some("s" | "m" | "l")) {
            return Err(ProductSpaceError::BadRequest(""));
        }
    }
    let get_i = |k: &str| obj.get(k).and_then(Value::as_i64).ok_or(ProductSpaceError::BadRequest(""));
    let x = get_i("x")?;
    let y = get_i("y")?;
    let w = get_i("w")?;
    let h = get_i("h")?;
    if w < min_width || w > width || h < 160 || h > 2000 || x < 0 || x > width - w || y < 0 || y > 20000 - h {
        return Err(ProductSpaceError::BadRequest(""));
    }
    Ok((x, y, w, h))
}

fn validate_layout(val: &Value, personal: bool) -> Result<Value, ProductSpaceError> {
    let Some(obj) = val.as_object() else {
        return Err(ProductSpaceError::BadRequest(""));
    };
    let ver = obj.get("version").and_then(Value::as_i64).ok_or(ProductSpaceError::BadRequest(""))?;
    if !matches!(ver, 1 | 2 | 3) {
        return Err(ProductSpaceError::BadRequest(""));
    }
    let encoded_len = serde_json::to_string(val).map(|s| s.len()).unwrap_or(usize::MAX);
    let max_len = match ver {
        3 => 32768,
        2 => 8192,
        _ => 4096,
    };
    if encoded_len > max_len {
        return Err(ProductSpaceError::BadRequest(""));
    }

    if ver == 3 {
        let has_shortcuts = obj.contains_key("shortcuts");
        if has_shortcuts && !personal {
            return Err(ProductSpaceError::BadRequest(""));
        }
        let expected_keys = if has_shortcuts { 6 } else { 5 };
        if obj.len() != expected_keys {
            return Err(ProductSpaceError::BadRequest(""));
        }
        for k in obj.keys() {
            let ok = matches!(k.as_str(), "version" | "widgets" | "source" | "view" | "guide")
                || (personal && k == "shortcuts");
            if !ok {
                return Err(ProductSpaceError::BadRequest(""));
            }
        }
        if has_shortcuts {
            let Some(sc) = obj.get("shortcuts").and_then(Value::as_array) else {
                return Err(ProductSpaceError::BadRequest(""));
            };
            if sc.len() > 9 {
                return Err(ProductSpaceError::BadRequest(""));
            }
            let mut seen_sc = HashSet::new();
            for item in sc {
                let Some(s) = item.as_str() else {
                    return Err(ProductSpaceError::BadRequest(""));
                };
                if !SHORTCUT_IDS.contains(&s) || !seen_sc.insert(s.to_string()) {
                    return Err(ProductSpaceError::BadRequest(""));
                }
            }
        }
        if !matches!(obj.get("guide").and_then(Value::as_str), Some("pending" | "later" | "done"))
            || !matches!(obj.get("source").and_then(Value::as_str), Some("all" | "files" | "pages"))
            || !matches!(obj.get("view").and_then(Value::as_str), Some("recent" | "favorites"))
        {
            return Err(ProductSpaceError::BadRequest(""));
        }
        let Some(widgets) = obj.get("widgets").and_then(Value::as_array) else {
            return Err(ProductSpaceError::BadRequest(""));
        };
        if widgets.len() > 20 {
            return Err(ProductSpaceError::BadRequest(""));
        }
        let mut out_val = val.clone();
        let out_widgets = out_val.get_mut("widgets").and_then(Value::as_array_mut).unwrap();
        let mut seen_ids = HashSet::new();
        let mut seen_legacy = HashSet::new();
        let mut desktop_anchors: Vec<(i64, i64, i64, i64)> = Vec::new();
        let mut mobile_anchors: Vec<(i64, i64, i64, i64)> = Vec::new();

        for w in out_widgets.iter_mut() {
            let Some(wobj) = w.as_object_mut() else {
                return Err(ProductSpaceError::BadRequest(""));
            };
            if wobj.len() != 7 {
                return Err(ProductSpaceError::BadRequest(""));
            }
            for k in wobj.keys() {
                if !matches!(k.as_str(), "id" | "type" | "source" | "visible" | "locked" | "desktop" | "mobile") {
                    return Err(ProductSpaceError::BadRequest(""));
                }
            }
            let id = wobj.get("id").and_then(Value::as_str).ok_or(ProductSpaceError::BadRequest(""))?;
            let id_valid = !id.is_empty()
                && id.len() <= 64
                && id.as_bytes()[0].is_ascii_lowercase()
                && id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-');
            if !id_valid || !seen_ids.insert(id.to_string()) {
                return Err(ProductSpaceError::BadRequest(""));
            }
            let wtype = wobj.get("type").and_then(Value::as_str).ok_or(ProductSpaceError::BadRequest(""))?.to_string();
            let allowed_type = if personal {
                matches!(
                    wtype.as_str(),
                    "my_tasks"
                        | "briefing"
                        | "recent"
                        | "favorites"
                        | "space_notice"
                        | "space_event"
                        | "space_task"
                        | "legacy_recent"
                        | "legacy_services"
                        | "legacy_tools"
                        | "legacy_stories"
                )
            } else {
                matches!(
                    wtype.as_str(),
                    "space_notice" | "space_task" | "space_event" | "space_file" | "space_story"
                )
            };
            if !allowed_type {
                return Err(ProductSpaceError::BadRequest(""));
            }
            if wtype.starts_with("legacy_") && !seen_legacy.insert(wtype.clone()) {
                return Err(ProductSpaceError::BadRequest(""));
            }
            let visible = wobj.get("visible").and_then(Value::as_bool).ok_or(ProductSpaceError::BadRequest(""))?;
            let locked = wobj.get("locked").and_then(Value::as_bool).ok_or(ProductSpaceError::BadRequest(""))?;
            let Some(src_obj) = wobj.get("source").and_then(Value::as_object) else {
                return Err(ProductSpaceError::BadRequest(""));
            };
            let normalized_src = if wtype.starts_with("space_") {
                if src_obj.len() != 2 || !src_obj.contains_key("space_id") || !src_obj.contains_key("scope") {
                    return Err(ProductSpaceError::BadRequest(""));
                }
                let sid = src_obj.get("space_id").and_then(Value::as_str).ok_or(ProductSpaceError::BadRequest(""))?;
                let parsed = parse_uuid_v4(sid).map_err(|_| ProductSpaceError::BadRequest(""))?;
                let scope = src_obj.get("scope").and_then(Value::as_str).ok_or(ProductSpaceError::BadRequest(""))?;
                if !matches!(scope, "all" | "mine") || (scope == "mine" && (wtype != "space_task" || !personal)) {
                    return Err(ProductSpaceError::BadRequest(""));
                }
                json!({ "space_id": parsed.to_string(), "scope": scope })
            } else if matches!(wtype.as_str(), "recent" | "favorites") {
                if src_obj.len() != 1 || !matches!(src_obj.get("kind").and_then(Value::as_str), Some("all" | "files" | "pages")) {
                    return Err(ProductSpaceError::BadRequest(""));
                }
                Value::Object(src_obj.clone())
            } else {
                if !src_obj.is_empty() {
                    return Err(ProductSpaceError::BadRequest(""));
                }
                json!({})
            };
            wobj.insert("source".to_string(), normalized_src);

            let d_box = parse_geometry(wobj.get("desktop").ok_or(ProductSpaceError::BadRequest(""))?, 1200, 240, true)?;
            let m_box = parse_geometry(wobj.get("mobile").ok_or(ProductSpaceError::BadRequest(""))?, 360, 160, true)?;
            if visible && locked {
                for &(ox, oy, ow, oh) in &desktop_anchors {
                    if d_box.0 < ox + ow && ox < d_box.0 + d_box.2 && d_box.1 < oy + oh && oy < d_box.1 + d_box.3 {
                        return Err(ProductSpaceError::BadRequest("locked_overlap"));
                    }
                }
                desktop_anchors.push(d_box);
                for &(ox, oy, ow, oh) in &mobile_anchors {
                    if m_box.0 < ox + ow && ox < m_box.0 + m_box.2 && m_box.1 < oy + oh && oy < m_box.1 + m_box.3 {
                        return Err(ProductSpaceError::BadRequest("locked_overlap"));
                    }
                }
                mobile_anchors.push(m_box);
            }
        }
        return Ok(out_val);
    }

    // v1 / v2
    if obj.len() != 4 {
        return Err(ProductSpaceError::BadRequest(""));
    }
    for k in obj.keys() {
        if !matches!(k.as_str(), "version" | "widgets" | "source" | "view") {
            return Err(ProductSpaceError::BadRequest(""));
        }
    }
    if !matches!(obj.get("source").and_then(Value::as_str), Some("all" | "files" | "pages"))
        || !matches!(obj.get("view").and_then(Value::as_str), Some("recent" | "favorites"))
    {
        return Err(ProductSpaceError::BadRequest(""));
    }
    let allowed_ids: &[&str] = if personal {
        &["recent", "services", "tools", "stories"]
    } else {
        &SPACE_KINDS
    };
    let Some(widgets) = obj.get("widgets").and_then(Value::as_array) else {
        return Err(ProductSpaceError::BadRequest(""));
    };
    if widgets.len() != allowed_ids.len() {
        return Err(ProductSpaceError::BadRequest(""));
    }
    let mut seen = HashSet::new();
    for w in widgets {
        let Some(wobj) = w.as_object() else {
            return Err(ProductSpaceError::BadRequest(""));
        };
        if ver == 1 {
            if wobj.len() != 3 || !wobj.contains_key("id") || !wobj.contains_key("visible") || !wobj.contains_key("size") {
                return Err(ProductSpaceError::BadRequest(""));
            }
            if !matches!(wobj.get("size").and_then(Value::as_str), Some("wide" | "small")) {
                return Err(ProductSpaceError::BadRequest(""));
            }
        } else {
            if wobj.len() != 4
                || !wobj.contains_key("id")
                || !wobj.contains_key("visible")
                || !wobj.contains_key("desktop")
                || !wobj.contains_key("mobile")
            {
                return Err(ProductSpaceError::BadRequest(""));
            }
            parse_geometry(wobj.get("desktop").unwrap(), 1200, 240, false)?;
            parse_geometry(wobj.get("mobile").unwrap(), 360, 160, false)?;
        }
        let id = wobj.get("id").and_then(Value::as_str).ok_or(ProductSpaceError::BadRequest(""))?;
        if !allowed_ids.contains(&id) || !seen.insert(id.to_string()) || wobj.get("visible").and_then(Value::as_bool).is_none() {
            return Err(ProductSpaceError::BadRequest(""));
        }
    }
    Ok(val.clone())
}

async fn verify_layout_sources(
    db: &Database,
    user_id: i64,
    layout: &Value,
    expected_space_id: Option<Uuid>,
) -> Result<(), ProductSpaceError> {
    if layout.get("version").and_then(Value::as_i64) != Some(3) {
        return Ok(());
    }
    let Some(widgets) = layout.get("widgets").and_then(Value::as_array) else {
        return Ok(());
    };
    let mut checked = HashSet::new();
    for w in widgets {
        let wtype = w.get("type").and_then(Value::as_str).unwrap_or("");
        if !wtype.starts_with("space_") {
            continue;
        }
        let src_id_str = w
            .pointer("/source/space_id")
            .and_then(Value::as_str)
            .unwrap_or("");
        let src_id = Uuid::parse_str(src_id_str).map_err(|_| ProductSpaceError::BadRequest(""))?;
        if let Some(exp) = expected_space_id {
            if src_id != exp {
                return Err(ProductSpaceError::BadRequest(""));
            }
            continue;
        }
        if checked.insert(src_id) {
            let Ok(Some(sp)) = db.find_product_space_for_user(src_id, user_id).await else {
                return Err(ProductSpaceError::NotFound);
            };
            if sp.status != "active" {
                return Err(ProductSpaceError::Forbidden);
            }
        }
    }
    Ok(())
}

async fn load_dashboard_json(db: &Database, user_id: i64, space_id: Option<Uuid>) -> Result<Value, ProductSpaceError> {
    if let Ok(Some((layout, rev))) = db.get_dashboard_raw(space_id, user_id).await {
        return Ok(json!({ "layout": layout, "revision": rev }));
    }
    let space_hint = if let Some(sid) = space_id {
        let s = db
            .find_product_space_for_user(sid, user_id)
            .await
            .map_err(|_| ProductSpaceError::NotFound)?
            .ok_or(ProductSpaceError::NotFound)?;
        Some((s.id, s.kind))
    } else {
        let spaces = db.list_active_spaces_two(user_id).await.unwrap_or_default();
        if spaces.len() == 1 {
            Some(spaces[0].clone())
        } else {
            None
        }
    };
    let layout = default_widget_layout(
        space_hint.as_ref().map(|(id, k)| (*id, k.as_str())),
        space_id.is_some(),
    );
    Ok(json!({ "layout": layout, "revision": 0 }))
}

fn seoul_now() -> DateTime<FixedOffset> {
    let offset = FixedOffset::east_opt(9 * 3600).unwrap();
    Utc::now().with_timezone(&offset)
}

fn parse_seoul_date(v: Option<&Value>) -> Result<Option<DateTime<Utc>>, ProductSpaceError> {
    let Some(val) = v else {
        return Ok(None);
    };
    if val.is_null() {
        return Ok(None);
    }
    let Some(s) = val.as_str() else {
        return Err(ProductSpaceError::BadRequest(""));
    };
    if s.is_empty() {
        return Ok(None);
    }
    if s.len() > 40 {
        return Err(ProductSpaceError::BadRequest(""));
    }
    if let Ok(dt) = DateTime::parse_from_rfc3339(s) {
        return Ok(Some(dt.with_timezone(&Utc)));
    }
    let offset = FixedOffset::east_opt(9 * 3600).unwrap();
    for fmt in ["%Y-%m-%dT%H:%M:%S", "%Y-%m-%dT%H:%M"] {
        if let Ok(ndt) = NaiveDateTime::parse_from_str(s, fmt) {
            if let Some(dt) = offset.from_local_datetime(&ndt).single() {
                return Ok(Some(dt.with_timezone(&Utc)));
            }
        }
    }
    if let Ok(nd) = NaiveDate::parse_from_str(s, "%Y-%m-%d") {
        let ndt = nd.and_hms_opt(0, 0, 0).unwrap();
        if let Some(dt) = offset.from_local_datetime(&ndt).single() {
            return Ok(Some(dt.with_timezone(&Utc)));
        }
    }
    Err(ProductSpaceError::BadRequest(""))
}

fn audit_ps(state: &AppState, ctx: &RequestContext, user: &moa_db::models::UserRow, action: &str, target: &str, detail: Option<&Value>) {
    let db = state.db.clone();
    let audit_file = state.config.audit_log_file.clone();
    let req_id = ctx.request_id;
    let uid = user.id;
    let uname = user.username.clone();
    let urole = user.role.clone();
    let ip = ctx.client_ip.clone();
    let ua = ctx.user_agent.clone();
    let act_owned = format!("product.{action}");
    let target_owned = target.to_string();
    let det_owned = detail.cloned();
    tokio::spawn(async move {
        let _ = db
            .insert_audit_log(
                &AuditInput {
                    request_id: req_id,
                    actor_id: Some(uid),
                    actor_name: Some(&uname),
                    actor_role: Some(&urole),
                    action: &act_owned,
                    target_type: Some("product_space"),
                    target_id: None,
                    target_name: Some(&target_owned),
                    access_level: None,
                    result: "allow",
                    reason: None,
                    ip: ip.as_deref(),
                    user_agent: ua.as_deref(),
                    detail: det_owned.as_ref(),
                    summary: "공간 작업",
                },
                &audit_file,
            )
            .await;
    });
}

// ─── API Handlers ────────────────────────────────────────────────────────────

pub async fn get_home_dashboard(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let sess = match require_gated_api_session(&state, &ctx, &headers, "GET /api/me/home-dashboard", false).await {
        Ok(s) => s,
        Err(res) => return res,
    };
    match load_dashboard_json(&state.db, sess.user.id, None).await {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => ps_error(e, None),
    }
}

pub async fn patch_home_dashboard(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    let sess = match require_gated_api_session(&state, &ctx, &headers, "PATCH /api/me/home-dashboard", true).await {
        Ok(s) => s,
        Err(res) => return res,
    };
    let Some(obj) = body.as_object() else {
        return ps_error(ProductSpaceError::BadRequest(""), None);
    };
    if obj.len() != 2 || !obj.contains_key("layout") || !obj.contains_key("revision") {
        return ps_error(ProductSpaceError::BadRequest(""), None);
    }
    let Some(rev) = obj.get("revision").and_then(Value::as_i64).filter(|&r| r >= 0 && r <= i64::from(i32::MAX)) else {
        return ps_error(ProductSpaceError::BadRequest(""), None);
    };
    let layout = match validate_layout(obj.get("layout").unwrap(), true) {
        Ok(l) => l,
        Err(e) => return ps_error(e, None),
    };
    if sess.acting {
        return ps_error(ProductSpaceError::Forbidden, None);
    }
    if let Err(e) = verify_layout_sources(&state.db, sess.user.id, &layout, None).await {
        return ps_error(e, None);
    }
    match state
        .db
        .save_dashboard_tx(None, sess.user.id, &sess.user.role, sess.acting, rev as i32, layout)
        .await
    {
        Ok(Ok((saved, next_rev))) => {
            audit_ps(&state, &ctx, &sess.user, "dashboard.save", &sess.user.id.to_string(), None);
            (StatusCode::OK, Json(json!({ "layout": saved, "revision": next_rev }))).into_response()
        }
        Ok(Err(e)) => ps_error(e, None),
        Err(_) => ps_error(ProductSpaceError::BadRequest(""), None),
    }
}

pub async fn get_product_home(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let sess = match require_gated_api_session(&state, &ctx, &headers, "GET /api/me/product-home", false).await {
        Ok(s) => s,
        Err(res) => return res,
    };
    let Ok(dash) = load_dashboard_json(&state.db, sess.user.id, None).await else {
        return ps_error(ProductSpaceError::NotFound, None);
    };
    let perms = load_user_perms(&state, &sess.user.role).await.unwrap_or_default();
    let mut widgets = Map::new();
    let mut truncated = Map::new();
    for kind in SPACE_KINDS {
        let rows = state
            .db
            .visible_space_items(
                sess.user.id,
                &sess.user.role,
                sess.user.team_id,
                &perms,
                None,
                Some(kind),
                None,
                7,
            )
            .await
            .unwrap_or_default();
        let is_trunc = rows.len() > 6;
        let items: Vec<Value> = rows
            .into_iter()
            .take(6)
            .map(|r| serialize_space_item(sess.user.id, &sess.user.role, sess.acting, &r))
            .collect();
        widgets.insert(kind.to_string(), Value::Array(items));
        truncated.insert(kind.to_string(), Value::Bool(is_trunc));
    }
    (
        StatusCode::OK,
        Json(json!({
            "layout": dash["layout"],
            "revision": dash["revision"],
            "widgets": Value::Object(widgets),
            "truncated": Value::Object(truncated),
        })),
    )
        .into_response()
}

pub async fn get_product_spaces(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let sess = match require_gated_api_session(&state, &ctx, &headers, "GET /api/product-spaces", false).await {
        Ok(s) => s,
        Err(res) => return res,
    };
    let rows = state.db.list_my_product_spaces(sess.user.id).await.unwrap_or_default();
    let spaces: Vec<Value> = rows
        .iter()
        .map(|s| serialize_space(&sess.user.role, sess.acting, s))
        .collect();
    (
        StatusCode::OK,
        Json(json!({
            "can_create": can_community_write(&sess.user.role) && !sess.acting,
            "spaces": spaces,
        })),
    )
        .into_response()
}

pub async fn post_product_space(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    let sess = match require_gated_api_session(&state, &ctx, &headers, "POST /api/product-spaces", true).await {
        Ok(s) => s,
        Err(res) => return res,
    };
    if !can_community_write(&sess.user.role) || sess.acting {
        return ps_error(ProductSpaceError::Forbidden, None);
    }
    let Some(obj) = body.as_object() else {
        return ps_error(ProductSpaceError::BadRequest(""), None);
    };
    for k in obj.keys() {
        if !matches!(k.as_str(), "name" | "kind") {
            return ps_error(ProductSpaceError::BadRequest(""), None);
        }
    }
    let name = match validate_text(obj.get("name"), 100, false) {
        Ok(n) => n,
        Err(e) => return ps_error(e, None),
    };
    let Some(kind @ ("company" | "group")) = obj.get("kind").and_then(Value::as_str) else {
        return ps_error(ProductSpaceError::BadRequest(""), None);
    };
    match state.db.create_product_space_tx(sess.user.id, &name, kind).await {
        Ok(Ok(s)) => {
            audit_ps(&state, &ctx, &sess.user, "space.create", &s.id.to_string(), None);
            (
                StatusCode::CREATED,
                Json(json!({ "space": serialize_space(&sess.user.role, sess.acting, &s) })),
            )
                .into_response()
        }
        Ok(Err(e)) => ps_error(e, None),
        Err(_) => ps_error(ProductSpaceError::BadRequest(""), None),
    }
}

pub async fn post_product_space_join(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    let sess = match require_gated_api_session(&state, &ctx, &headers, "POST /api/product-spaces/join", true).await {
        Ok(s) => s,
        Err(res) => return res,
    };
    if !can_community_write(&sess.user.role) || sess.acting {
        return ps_error(ProductSpaceError::Forbidden, None);
    }
    let Some(obj) = body.as_object() else {
        return ps_error(ProductSpaceError::BadRequest(""), None);
    };
    if obj.len() != 1 || !obj.contains_key("token") {
        return ps_error(ProductSpaceError::BadRequest(""), None);
    }
    let Some(tok) = obj.get("token").and_then(Value::as_str) else {
        return ps_error(ProductSpaceError::NotFound, None);
    };
    if tok.len() != 64 || !tok.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return ps_error(ProductSpaceError::NotFound, None);
    }
    let hash = hex::encode(Sha256::digest(tok.as_bytes()));
    match state.db.join_space_by_token_tx(&hash, sess.user.id).await {
        Ok(Ok((s, joined_role))) => {
            if let Some(role_after) = joined_role {
                let det = json!({ "member_id": sess.user.id, "role_after": role_after });
                audit_ps(&state, &ctx, &sess.user, "member.join", &s.id.to_string(), Some(&det));
            }
            (
                StatusCode::OK,
                Json(json!({ "space": serialize_space(&sess.user.role, sess.acting, &s) })),
            )
                .into_response()
        }
        Ok(Err(e)) => ps_error(e, None),
        Err(_) => ps_error(ProductSpaceError::NotFound, None),
    }
}

pub async fn get_product_space(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(sid_str): AxumPath<String>,
) -> Response {
    let sess = match require_gated_api_session(&state, &ctx, &headers, "GET /api/product-spaces/{id}", false).await {
        Ok(s) => s,
        Err(res) => return res,
    };
    let Ok(sid) = parse_uuid_v4(&sid_str) else {
        return ps_error(ProductSpaceError::NotFound, None);
    };
    match state.db.find_product_space_for_user(sid, sess.user.id).await {
        Ok(Some(s)) if s.member_active => (
            StatusCode::OK,
            Json(json!({ "space": serialize_space(&sess.user.role, sess.acting, &s) })),
        )
            .into_response(),
        _ => ps_error(ProductSpaceError::NotFound, None),
    }
}

pub async fn patch_product_space(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(sid_str): AxumPath<String>,
    Json(body): Json<Value>,
) -> Response {
    let sess = match require_gated_api_session(&state, &ctx, &headers, "PATCH /api/product-spaces/{id}", true).await {
        Ok(s) => s,
        Err(res) => return res,
    };
    if !can_community_write(&sess.user.role) || sess.acting {
        return ps_error(ProductSpaceError::Forbidden, None);
    }
    let Ok(sid) = parse_uuid_v4(&sid_str) else {
        return ps_error(ProductSpaceError::NotFound, None);
    };
    let Some(obj) = body.as_object() else {
        return ps_error(ProductSpaceError::BadRequest(""), None);
    };
    if obj.is_empty() {
        return ps_error(ProductSpaceError::BadRequest(""), None);
    }
    for k in obj.keys() {
        if !matches!(k.as_str(), "name" | "status") {
            return ps_error(ProductSpaceError::BadRequest(""), None);
        }
    }
    let new_name = if let Some(nv) = obj.get("name") {
        match validate_text(Some(nv), 100, false) {
            Ok(n) => Some(n),
            Err(e) => return ps_error(e, None),
        }
    } else {
        None
    };
    let new_status = if let Some(sv) = obj.get("status") {
        let Some(st @ ("active" | "archived")) = sv.as_str() else {
            return ps_error(ProductSpaceError::BadRequest(""), None);
        };
        Some(st)
    } else {
        None
    };
    match state
        .db
        .update_product_space_tx(
            sid,
            sess.user.id,
            &sess.user.role,
            sess.acting,
            new_name.as_deref(),
            new_status,
        )
        .await
    {
        Ok(Ok(s)) => {
            audit_ps(&state, &ctx, &sess.user, "space.update", &sid.to_string(), None);
            (
                StatusCode::OK,
                Json(json!({ "space": serialize_space(&sess.user.role, sess.acting, &s) })),
            )
                .into_response()
        }
        Ok(Err(e)) => ps_error(e, None),
        Err(_) => ps_error(ProductSpaceError::BadRequest(""), None),
    }
}

pub async fn get_product_space_home(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(sid_str): AxumPath<String>,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let sess = match require_gated_api_session(&state, &ctx, &headers, "GET /api/product-spaces/{id}/home", false).await {
        Ok(s) => s,
        Err(res) => return res,
    };
    let Ok(sid) = parse_uuid_v4(&sid_str) else {
        return ps_error(ProductSpaceError::NotFound, None);
    };
    if !q.is_empty() && (q.len() != 1 || q.get("view").map(String::as_str) != Some("layout")) {
        return ps_error(ProductSpaceError::BadRequest(""), None);
    }
    let include_contents = q.is_empty();
    let Ok(Some(s)) = state.db.find_product_space_for_user(sid, sess.user.id).await else {
        return ps_error(ProductSpaceError::NotFound, None);
    };
    let Ok(dash) = load_dashboard_json(&state.db, sess.user.id, Some(sid)).await else {
        return ps_error(ProductSpaceError::NotFound, None);
    };
    let space_json = serialize_space(&sess.user.role, sess.acting, &s);
    if !include_contents {
        return (
            StatusCode::OK,
            Json(json!({
                "space": space_json,
                "layout": dash["layout"],
                "revision": dash["revision"],
                "widgets": {},
                "truncated": {},
            })),
        )
            .into_response();
    }
    let perms = load_user_perms(&state, &sess.user.role).await.unwrap_or_default();
    let mut widgets = Map::new();
    let mut truncated = Map::new();
    for kind in SPACE_KINDS {
        let rows = state
            .db
            .visible_space_items(
                sess.user.id,
                &sess.user.role,
                sess.user.team_id,
                &perms,
                Some(sid),
                Some(kind),
                None,
                7,
            )
            .await
            .unwrap_or_default();
        let is_trunc = rows.len() > 6;
        let items: Vec<Value> = rows
            .into_iter()
            .take(6)
            .map(|r| serialize_space_item(sess.user.id, &sess.user.role, sess.acting, &r))
            .collect();
        widgets.insert(kind.to_string(), Value::Array(items));
        truncated.insert(kind.to_string(), Value::Bool(is_trunc));
    }
    (
        StatusCode::OK,
        Json(json!({
            "space": space_json,
            "layout": dash["layout"],
            "revision": dash["revision"],
            "widgets": Value::Object(widgets),
            "truncated": Value::Object(truncated),
        })),
    )
        .into_response()
}

pub async fn get_product_space_dashboard(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(sid_str): AxumPath<String>,
) -> Response {
    let sess = match require_gated_api_session(&state, &ctx, &headers, "GET /api/product-spaces/{id}/dashboard", false).await {
        Ok(s) => s,
        Err(res) => return res,
    };
    let Ok(sid) = parse_uuid_v4(&sid_str) else {
        return ps_error(ProductSpaceError::NotFound, None);
    };
    match load_dashboard_json(&state.db, sess.user.id, Some(sid)).await {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => ps_error(e, None),
    }
}

pub async fn patch_product_space_dashboard(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(sid_str): AxumPath<String>,
    Json(body): Json<Value>,
) -> Response {
    let sess = match require_gated_api_session(&state, &ctx, &headers, "PATCH /api/product-spaces/{id}/dashboard", true).await {
        Ok(s) => s,
        Err(res) => return res,
    };
    let Ok(sid) = parse_uuid_v4(&sid_str) else {
        return ps_error(ProductSpaceError::NotFound, None);
    };
    let Some(obj) = body.as_object() else {
        return ps_error(ProductSpaceError::BadRequest(""), None);
    };
    if obj.len() != 2 || !obj.contains_key("layout") || !obj.contains_key("revision") {
        return ps_error(ProductSpaceError::BadRequest(""), None);
    }
    let Some(rev) = obj.get("revision").and_then(Value::as_i64).filter(|&r| r >= 0 && r <= i64::from(i32::MAX)) else {
        return ps_error(ProductSpaceError::BadRequest(""), None);
    };
    let layout = match validate_layout(obj.get("layout").unwrap(), false) {
        Ok(l) => l,
        Err(e) => return ps_error(e, None),
    };
    if sess.acting {
        return ps_error(ProductSpaceError::Forbidden, None);
    }
    if let Err(e) = verify_layout_sources(&state.db, sess.user.id, &layout, Some(sid)).await {
        return ps_error(e, None);
    }
    match state
        .db
        .save_dashboard_tx(Some(sid), sess.user.id, &sess.user.role, sess.acting, rev as i32, layout)
        .await
    {
        Ok(Ok((saved, next_rev))) => {
            audit_ps(&state, &ctx, &sess.user, "dashboard.save", &sid.to_string(), None);
            (StatusCode::OK, Json(json!({ "layout": saved, "revision": next_rev }))).into_response()
        }
        Ok(Err(e)) => ps_error(e, None),
        Err(_) => ps_error(ProductSpaceError::BadRequest(""), None),
    }
}

pub async fn get_product_space_members(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(sid_str): AxumPath<String>,
) -> Response {
    let sess = match require_gated_api_session(&state, &ctx, &headers, "GET /api/product-spaces/{id}/members", false).await {
        Ok(s) => s,
        Err(res) => return res,
    };
    let Ok(sid) = parse_uuid_v4(&sid_str) else {
        return ps_error(ProductSpaceError::NotFound, None);
    };
    let Ok(Some(s)) = state.db.find_product_space_for_user(sid, sess.user.id).await else {
        return ps_error(ProductSpaceError::NotFound, None);
    };
    let members = state.db.list_space_members(sid).await.unwrap_or_default();
    (
        StatusCode::OK,
        Json(json!({
            "members": members,
            "me": sess.user.id,
            "space": serialize_space(&sess.user.role, sess.acting, &s),
        })),
    )
        .into_response()
}

pub async fn patch_product_space_member(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath((sid_str, uid)): AxumPath<(String, i64)>,
    Json(body): Json<Value>,
) -> Response {
    let sess = match require_gated_api_session(&state, &ctx, &headers, "PATCH /api/product-spaces/{id}/members/{num}", true).await {
        Ok(s) => s,
        Err(res) => return res,
    };
    if !can_community_write(&sess.user.role) || sess.acting {
        return ps_error(ProductSpaceError::Forbidden, None);
    }
    let Ok(sid) = parse_uuid_v4(&sid_str) else {
        return ps_error(ProductSpaceError::NotFound, None);
    };
    let Some(obj) = body.as_object() else {
        return ps_error(ProductSpaceError::BadRequest(""), None);
    };
    if obj.len() != 1 || !obj.contains_key("role") {
        return ps_error(ProductSpaceError::BadRequest(""), None);
    }
    let Some(role) = obj.get("role").and_then(Value::as_str).filter(|r| product_authz::is_valid_space_role(r)) else {
        return ps_error(ProductSpaceError::BadRequest(""), None);
    };
    match state
        .db
        .change_space_member_tx(sid, sess.user.id, &sess.user.role, sess.acting, uid, Some(role))
        .await
    {
        Ok(Ok((before, after))) => {
            let det = json!({ "member_id": uid, "role_before": before, "role_after": after });
            audit_ps(&state, &ctx, &sess.user, "member.change", &sid.to_string(), Some(&det));
            (StatusCode::OK, Json(json!({ "ok": true }))).into_response()
        }
        Ok(Err(e)) => ps_error(e, None),
        Err(_) => ps_error(ProductSpaceError::BadRequest(""), None),
    }
}

pub async fn delete_product_space_member(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath((sid_str, uid)): AxumPath<(String, i64)>,
) -> Response {
    let sess = match require_gated_api_session(&state, &ctx, &headers, "DELETE /api/product-spaces/{id}/members/{num}", true).await {
        Ok(s) => s,
        Err(res) => return res,
    };
    if !can_community_write(&sess.user.role) || sess.acting {
        return ps_error(ProductSpaceError::Forbidden, None);
    }
    let Ok(sid) = parse_uuid_v4(&sid_str) else {
        return ps_error(ProductSpaceError::NotFound, None);
    };
    match state
        .db
        .change_space_member_tx(sid, sess.user.id, &sess.user.role, sess.acting, uid, None)
        .await
    {
        Ok(Ok((before, after))) => {
            let det = json!({ "member_id": uid, "role_before": before, "role_after": after });
            audit_ps(&state, &ctx, &sess.user, "member.change", &sid.to_string(), Some(&det));
            (StatusCode::OK, Json(json!({ "ok": true }))).into_response()
        }
        Ok(Err(e)) => ps_error(e, None),
        Err(_) => ps_error(ProductSpaceError::BadRequest(""), None),
    }
}

pub async fn get_product_space_invites(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(sid_str): AxumPath<String>,
) -> Response {
    let sess = match require_gated_api_session(&state, &ctx, &headers, "GET /api/product-spaces/{id}/invites", false).await {
        Ok(s) => s,
        Err(res) => return res,
    };
    let Ok(sid) = parse_uuid_v4(&sid_str) else {
        return ps_error(ProductSpaceError::NotFound, None);
    };
    let Ok(Some(s)) = state.db.find_product_space_for_user(sid, sess.user.id).await else {
        return ps_error(ProductSpaceError::NotFound, None);
    };
    if !product_authz::manage(&sess.user.role, sess.acting, &s.status, s.member_active, &s.role) {
        return ps_error(ProductSpaceError::Forbidden, None);
    }
    let invites = state.db.list_space_invites(sid).await.unwrap_or_default();
    (StatusCode::OK, Json(json!({ "invites": invites }))).into_response()
}

pub async fn post_product_space_invite(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(sid_str): AxumPath<String>,
    Json(body): Json<Value>,
) -> Response {
    let sess = match require_gated_api_session(&state, &ctx, &headers, "POST /api/product-spaces/{id}/invites", true).await {
        Ok(s) => s,
        Err(res) => return res,
    };
    if !can_community_write(&sess.user.role) || sess.acting {
        return ps_error(ProductSpaceError::Forbidden, None);
    }
    let Ok(sid) = parse_uuid_v4(&sid_str) else {
        return ps_error(ProductSpaceError::NotFound, None);
    };
    let Some(obj) = body.as_object() else {
        return ps_error(ProductSpaceError::BadRequest(""), None);
    };
    for k in obj.keys() {
        if !matches!(k.as_str(), "role" | "expires_hours" | "max_uses") {
            return ps_error(ProductSpaceError::BadRequest(""), None);
        }
    }
    let role = match obj.get("role") {
        None => "member",
        Some(v) => match v.as_str() {
            Some(r) => r,
            None => return ps_error(ProductSpaceError::BadRequest(""), None),
        },
    };
    let hours = match obj.get("expires_hours") {
        None => 72i64,
        Some(v) => v.as_i64().unwrap_or(-1),
    };
    let max_uses = match obj.get("max_uses") {
        None => 1i64,
        Some(v) => v.as_i64().unwrap_or(-1),
    };
    if !(1..=168).contains(&hours) || !(1..=100).contains(&max_uses) {
        return ps_error(ProductSpaceError::BadRequest(""), None);
    }
    let mut raw = [0u8; 32];
    OsRng.fill_bytes(&mut raw);
    let token = hex::encode(raw);
    let token_hash = hex::encode(Sha256::digest(token.as_bytes()));
    match state
        .db
        .create_space_invite_tx(
            sid,
            sess.user.id,
            &sess.user.role,
            sess.acting,
            role,
            hours as i32,
            max_uses as i32,
            &token_hash,
        )
        .await
    {
        Ok(Ok(inv)) => {
            let det = json!({ "record_id": inv.id, "role_after": role });
            audit_ps(&state, &ctx, &sess.user, "invite.create", &sid.to_string(), Some(&det));
            (StatusCode::CREATED, Json(json!({ "invite": inv, "token": token }))).into_response()
        }
        Ok(Err(e)) => ps_error(e, None),
        Err(_) => ps_error(ProductSpaceError::BadRequest(""), None),
    }
}

pub async fn delete_product_space_invite(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath((sid_str, iid_str)): AxumPath<(String, String)>,
) -> Response {
    let sess = match require_gated_api_session(&state, &ctx, &headers, "DELETE /api/product-spaces/{id}/invites/{id}", true).await {
        Ok(s) => s,
        Err(res) => return res,
    };
    if !can_community_write(&sess.user.role) || sess.acting {
        return ps_error(ProductSpaceError::Forbidden, None);
    }
    let (Ok(sid), Ok(iid)) = (parse_uuid_v4(&sid_str), parse_uuid_v4(&iid_str)) else {
        return ps_error(ProductSpaceError::NotFound, None);
    };
    match state
        .db
        .revoke_space_invite_tx(sid, iid, sess.user.id, &sess.user.role, sess.acting)
        .await
    {
        Ok(Ok(())) => {
            let det = json!({ "record_id": iid });
            audit_ps(&state, &ctx, &sess.user, "invite.revoke", &sid.to_string(), Some(&det));
            (StatusCode::OK, Json(json!({ "ok": true }))).into_response()
        }
        Ok(Err(e)) => ps_error(e, None),
        Err(_) => ps_error(ProductSpaceError::NotFound, None),
    }
}

pub async fn post_product_space_transfer(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(sid_str): AxumPath<String>,
    Json(body): Json<Value>,
) -> Response {
    let sess = match require_gated_api_session(&state, &ctx, &headers, "POST /api/product-spaces/{id}/transfer", true).await {
        Ok(s) => s,
        Err(res) => return res,
    };
    if !can_community_write(&sess.user.role) || sess.acting {
        return ps_error(ProductSpaceError::Forbidden, None);
    }
    let Ok(sid) = parse_uuid_v4(&sid_str) else {
        return ps_error(ProductSpaceError::NotFound, None);
    };
    let Some(obj) = body.as_object() else {
        return ps_error(ProductSpaceError::BadRequest(""), None);
    };
    for k in obj.keys() {
        if !matches!(k.as_str(), "user_id" | "password" | "otp") {
            return ps_error(ProductSpaceError::BadRequest(""), None);
        }
    }
    let Some(target_uid) = obj.get("user_id").and_then(Value::as_i64) else {
        return ps_error(ProductSpaceError::BadRequest(""), None);
    };
    let Some(password) = obj.get("password").and_then(Value::as_str) else {
        return ps_error(ProductSpaceError::BadRequest(""), None);
    };
    if password.len() > MAX_PASSWORD_BYTES {
        return ps_error(ProductSpaceError::BadRequest(""), None);
    }
    let Ok(Some(s)) = state.db.find_product_space_for_user(sid, sess.user.id).await else {
        return ps_error(ProductSpaceError::NotFound, None);
    };
    if !product_authz::owner(&sess.user.role, sess.acting, s.member_active, &s.role) || s.status != "active" {
        return ps_error(ProductSpaceError::Forbidden, None);
    }
    let Ok(Some(uauth)) = state.db.find_user_auth_by_id(sess.user.id).await else {
        return ps_error(ProductSpaceError::Forbidden, None);
    };
    let mut verified = verify_argon2id_password(password, &uauth.password_hash);
    if verified && uauth.mfa_enabled {
        let otp_ok = obj
            .get("otp")
            .and_then(Value::as_str)
            .filter(|c| c.len() == 6 && c.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|code| {
                uauth
                    .mfa_secret
                    .as_deref()
                    .and_then(|sec| totp::verify_step(sec, code, 1, Utc::now().timestamp()))
            });
        if let Some(step) = otp_ok {
            verified = matches!(state.db.try_advance_mfa_step(sess.user.id, step).await, Ok(true));
        } else {
            verified = false;
        }
    }
    if !verified {
        let _ = state.db.record_failed_login(sess.user.id).await;
        return ps_error(ProductSpaceError::Forbidden, None);
    }
    let _ = state
        .db
        .set_session_reauth(&sess.session_id, sess.user.id, REAUTH_MINUTES)
        .await;

    match state
        .db
        .transfer_space_owner_tx(sid, sess.user.id, &sess.user.role, sess.acting, target_uid)
        .await
    {
        Ok(Ok(updated)) => {
            let det = json!({ "from_user": sess.user.id, "to_user": target_uid, "role_before": "owner", "role_after": "admin" });
            audit_ps(&state, &ctx, &sess.user, "owner.transfer", &sid.to_string(), Some(&det));
            (
                StatusCode::OK,
                Json(json!({ "space": serialize_space(&sess.user.role, sess.acting, &updated) })),
            )
                .into_response()
        }
        Ok(Err(e)) => ps_error(e, None),
        Err(_) => ps_error(ProductSpaceError::BadRequest(""), None),
    }
}

pub async fn get_product_space_items(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(sid_str): AxumPath<String>,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let sess = match require_gated_api_session(&state, &ctx, &headers, "GET /api/product-spaces/{id}/items", false).await {
        Ok(s) => s,
        Err(res) => return res,
    };
    let Ok(sid) = parse_uuid_v4(&sid_str) else {
        return ps_error(ProductSpaceError::NotFound, None);
    };
    let Ok(Some(_)) = state.db.find_product_space_for_user(sid, sess.user.id).await else {
        return ps_error(ProductSpaceError::NotFound, None);
    };
    let kind = q.get("kind").map(String::as_str);
    if let Some(k) = kind {
        if !SPACE_KINDS.contains(&k) {
            return ps_error(ProductSpaceError::BadRequest(""), None);
        }
    }
    let perms = load_user_perms(&state, &sess.user.role).await.unwrap_or_default();

    if q.contains_key("view") {
        let Some(kind_str) = kind else {
            return ps_error(ProductSpaceError::BadRequest(""), None);
        };
        for k in q.keys() {
            if !matches!(k.as_str(), "kind" | "view" | "assignee" | "limit") {
                return ps_error(ProductSpaceError::BadRequest(""), None);
            }
        }
        if q.get("view").map(String::as_str) != Some("dashboard") {
            return ps_error(ProductSpaceError::BadRequest(""), None);
        }
        let assignee = q.get("assignee").map(String::as_str).unwrap_or("all");
        if !matches!(assignee, "all" | "me") || (assignee == "me" && kind_str != "task") {
            return ps_error(ProductSpaceError::BadRequest(""), None);
        }
        let limit = match q.get("limit") {
            None => 8i64,
            Some(s) => match s.parse::<i64>() {
                Ok(n) if (1..=8).contains(&n) => n,
                _ => return ps_error(ProductSpaceError::BadRequest(""), None),
            },
        };
        let now_local = seoul_now();
        let day_start = now_local
            .date_naive()
            .and_hms_opt(0, 0, 0)
            .and_then(|ndt| now_local.offset().from_local_datetime(&ndt).single())
            .unwrap_or(now_local)
            .with_timezone(&Utc);
        let rows = state
            .db
            .dashboard_space_items(
                sess.user.id,
                &sess.user.role,
                sess.user.team_id,
                &perms,
                sid,
                kind_str,
                assignee,
                now_local.with_timezone(&Utc),
                day_start,
                limit + 1,
            )
            .await
            .unwrap_or_default();
        let is_trunc = rows.len() > limit as usize;
        let items: Vec<Value> = rows
            .into_iter()
            .take(limit as usize)
            .map(|r| serialize_space_item(sess.user.id, &sess.user.role, sess.acting, &r))
            .collect();
        return (
            StatusCode::OK,
            Json(json!({
                "items": items,
                "truncated": is_trunc,
                "as_of": now_local.to_rfc3339(),
            })),
        )
            .into_response();
    }

    let rows = state
        .db
        .visible_space_items(
            sess.user.id,
            &sess.user.role,
            sess.user.team_id,
            &perms,
            Some(sid),
            kind,
            None,
            101,
        )
        .await
        .unwrap_or_default();
    let is_trunc = rows.len() > 100;
    let items: Vec<Value> = rows
        .into_iter()
        .take(100)
        .map(|r| serialize_space_item(sess.user.id, &sess.user.role, sess.acting, &r))
        .collect();
    (
        StatusCode::OK,
        Json(json!({ "items": items, "truncated": is_trunc })),
    )
        .into_response()
}

pub async fn post_product_space_item(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(sid_str): AxumPath<String>,
    Json(body): Json<Value>,
) -> Response {
    let sess = match require_gated_api_session(&state, &ctx, &headers, "POST /api/product-spaces/{id}/items", true).await {
        Ok(s) => s,
        Err(res) => return res,
    };
    if !can_community_write(&sess.user.role) || sess.acting {
        return ps_error(ProductSpaceError::Forbidden, None);
    }
    let Ok(sid) = parse_uuid_v4(&sid_str) else {
        return ps_error(ProductSpaceError::NotFound, None);
    };
    let Some(obj) = body.as_object() else {
        return ps_error(ProductSpaceError::BadRequest(""), None);
    };
    if obj.contains_key("revision") {
        return ps_error(ProductSpaceError::BadRequest(""), None);
    }
    for k in obj.keys() {
        if !matches!(
            k.as_str(),
            "kind" | "title" | "body" | "status" | "assignee_id" | "due_at" | "starts_at" | "ends_at" | "file_id"
        ) {
            return ps_error(ProductSpaceError::BadRequest(""), None);
        }
    }
    let Some(kind) = obj.get("kind").and_then(Value::as_str).filter(|k| SPACE_KINDS.contains(k)) else {
        return ps_error(ProductSpaceError::BadRequest(""), None);
    };
    let title = match validate_text(obj.get("title"), 200, false) {
        Ok(t) => t,
        Err(e) => return ps_error(e, None),
    };
    let item_body = match obj.get("body") {
        None => String::new(),
        Some(v) => match validate_text(Some(v), 20000, true) {
            Ok(b) => b,
            Err(e) => return ps_error(e, None),
        },
    };
    let status = match obj.get("status") {
        None => "todo",
        Some(v) => match v.as_str() {
            Some(st @ ("todo" | "doing" | "done")) => st,
            _ => return ps_error(ProductSpaceError::BadRequest(""), None),
        },
    };
    let due_at = match parse_seoul_date(obj.get("due_at")) {
        Ok(d) => d,
        Err(e) => return ps_error(e, None),
    };
    let starts_at = match parse_seoul_date(obj.get("starts_at")) {
        Ok(d) => d,
        Err(e) => return ps_error(e, None),
    };
    let ends_at = match parse_seoul_date(obj.get("ends_at")) {
        Ok(d) => d,
        Err(e) => return ps_error(e, None),
    };
    if ends_at.is_some() && (starts_at.is_none() || ends_at.unwrap() < starts_at.unwrap()) {
        return ps_error(ProductSpaceError::BadRequest(""), None);
    }
    if kind == "event" && starts_at.is_none() {
        return ps_error(ProductSpaceError::BadRequest(""), None);
    }
    let assignee_id = match obj.get("assignee_id") {
        None | Some(Value::Null) => None,
        Some(v) => match v.as_i64() {
            Some(id) if kind == "task" => Some(id),
            _ => return ps_error(ProductSpaceError::BadRequest(""), None),
        },
    };
    let file_id = if kind == "file" {
        let Some(fid_str) = obj.get("file_id").and_then(Value::as_str) else {
            return ps_error(ProductSpaceError::BadRequest(""), None);
        };
        match parse_uuid_v4(fid_str) {
            Ok(u) => Some(u),
            Err(_) => return ps_error(ProductSpaceError::BadRequest(""), None),
        }
    } else if matches!(obj.get("file_id"), None | Some(Value::Null)) {
        None
    } else {
        return ps_error(ProductSpaceError::BadRequest(""), None);
    };

    let perms = load_user_perms(&state, &sess.user.role).await.unwrap_or_default();
    match state
        .db
        .create_space_item_tx(
            sid,
            sess.user.id,
            &sess.user.role,
            sess.acting,
            kind,
            &title,
            &item_body,
            status,
            assignee_id,
            due_at,
            starts_at,
            ends_at,
            file_id,
            &perms,
            sess.user.team_id,
        )
        .await
    {
        Ok(Ok(row)) => {
            let det = json!({ "record_id": row.id });
            audit_ps(&state, &ctx, &sess.user, "item.create", &sid.to_string(), Some(&det));
            (
                StatusCode::CREATED,
                Json(json!({ "item": serialize_space_item(sess.user.id, &sess.user.role, sess.acting, &row) })),
            )
                .into_response()
        }
        Ok(Err(e)) => ps_error(e, None),
        Err(_) => ps_error(ProductSpaceError::BadRequest(""), None),
    }
}

pub async fn get_product_space_item(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath((sid_str, iid_str)): AxumPath<(String, String)>,
) -> Response {
    let sess = match require_gated_api_session(&state, &ctx, &headers, "GET /api/product-spaces/{id}/items/{id}", false).await {
        Ok(s) => s,
        Err(res) => return res,
    };
    let (Ok(sid), Ok(iid)) = (parse_uuid_v4(&sid_str), parse_uuid_v4(&iid_str)) else {
        return ps_error(ProductSpaceError::NotFound, None);
    };
    let Ok(Some(_)) = state.db.find_product_space_for_user(sid, sess.user.id).await else {
        return ps_error(ProductSpaceError::NotFound, None);
    };
    let perms = load_user_perms(&state, &sess.user.role).await.unwrap_or_default();
    let mut rows = state
        .db
        .visible_space_items(
            sess.user.id,
            &sess.user.role,
            sess.user.team_id,
            &perms,
            Some(sid),
            None,
            Some(iid),
            1,
        )
        .await
        .unwrap_or_default();
    match rows.pop() {
        Some(row) => (
            StatusCode::OK,
            Json(json!({ "item": serialize_space_item(sess.user.id, &sess.user.role, sess.acting, &row) })),
        )
            .into_response(),
        None => ps_error(ProductSpaceError::NotFound, None),
    }
}

pub async fn patch_product_space_item(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath((sid_str, iid_str)): AxumPath<(String, String)>,
    Json(body): Json<Value>,
) -> Response {
    let sess = match require_gated_api_session(&state, &ctx, &headers, "PATCH /api/product-spaces/{id}/items/{id}", true).await {
        Ok(s) => s,
        Err(res) => return res,
    };
    if !can_community_write(&sess.user.role) || sess.acting {
        return ps_error(ProductSpaceError::Forbidden, None);
    }
    let (Ok(sid), Ok(iid)) = (parse_uuid_v4(&sid_str), parse_uuid_v4(&iid_str)) else {
        return ps_error(ProductSpaceError::NotFound, None);
    };
    let Some(obj) = body.as_object() else {
        return ps_error(ProductSpaceError::BadRequest(""), None);
    };
    for k in obj.keys() {
        if !matches!(
            k.as_str(),
            "kind" | "title" | "body" | "status" | "assignee_id" | "due_at" | "starts_at" | "ends_at" | "file_id" | "revision"
        ) {
            return ps_error(ProductSpaceError::BadRequest(""), None);
        }
    }
    let Some(rev) = obj.get("revision").and_then(Value::as_i64).and_then(|v| i32::try_from(v).ok()) else {
        return ps_error(ProductSpaceError::Conflict("revision_conflict"), None);
    };
    let title = if let Some(v) = obj.get("title") {
        match validate_text(Some(v), 200, false) {
            Ok(t) => Some(t),
            Err(e) => return ps_error(e, None),
        }
    } else {
        None
    };
    let item_body = if let Some(v) = obj.get("body") {
        match validate_text(Some(v), 20000, true) {
            Ok(b) => Some(b),
            Err(e) => return ps_error(e, None),
        }
    } else {
        None
    };
    let status = if let Some(v) = obj.get("status") {
        let Some(st @ ("todo" | "doing" | "done")) = v.as_str() else {
            return ps_error(ProductSpaceError::BadRequest(""), None);
        };
        Some(st)
    } else {
        None
    };
    let due_at = if obj.contains_key("due_at") {
        match parse_seoul_date(obj.get("due_at")) {
            Ok(d) => Some(d),
            Err(e) => return ps_error(e, None),
        }
    } else {
        None
    };
    let starts_at = if obj.contains_key("starts_at") {
        match parse_seoul_date(obj.get("starts_at")) {
            Ok(d) => Some(d),
            Err(e) => return ps_error(e, None),
        }
    } else {
        None
    };
    let ends_at = if obj.contains_key("ends_at") {
        match parse_seoul_date(obj.get("ends_at")) {
            Ok(d) => Some(d),
            Err(e) => return ps_error(e, None),
        }
    } else {
        None
    };
    let assignee_id = if let Some(v) = obj.get("assignee_id") {
        if v.is_null() {
            Some(None)
        } else if let Some(id) = v.as_i64() {
            Some(Some(id))
        } else {
            return ps_error(ProductSpaceError::BadRequest(""), None);
        }
    } else {
        None
    };
    let file_id = if let Some(v) = obj.get("file_id") {
        if v.is_null() {
            Some(None)
        } else if let Some(s) = v.as_str() {
            match parse_uuid_v4(s) {
                Ok(u) => Some(Some(u)),
                Err(_) => return ps_error(ProductSpaceError::BadRequest(""), None),
            }
        } else {
            return ps_error(ProductSpaceError::BadRequest(""), None);
        }
    } else {
        None
    };

    let perms = load_user_perms(&state, &sess.user.role).await.unwrap_or_default();
    if let Some(k) = obj.get("kind").and_then(Value::as_str) {
        let existing = state
            .db
            .visible_space_items(sess.user.id, &sess.user.role, sess.user.team_id, &perms, Some(sid), None, Some(iid), 1)
            .await
            .unwrap_or_default();
        if let Some(old) = existing.first() {
            if old.kind != k {
                return ps_error(ProductSpaceError::BadRequest(""), None);
            }
        }
    }

    match state
        .db
        .update_or_delete_space_item_tx(
            sid,
            iid,
            sess.user.id,
            &sess.user.role,
            sess.acting,
            sess.user.team_id,
            &perms,
            false,
            Some(rev),
            title.as_deref(),
            item_body.as_deref(),
            status,
            assignee_id,
            due_at,
            starts_at,
            ends_at,
            file_id,
        )
        .await
    {
        Ok(Ok(Some(row))) => {
            let det = json!({ "record_id": iid });
            audit_ps(&state, &ctx, &sess.user, "item.update", &sid.to_string(), Some(&det));
            (
                StatusCode::OK,
                Json(json!({ "item": serialize_space_item(sess.user.id, &sess.user.role, sess.acting, &row) })),
            )
                .into_response()
        }
        Ok(Ok(None)) => ps_error(ProductSpaceError::NotFound, None),
        Ok(Err(e)) => ps_error(e, None),
        Err(_) => ps_error(ProductSpaceError::BadRequest(""), None),
    }
}

pub async fn delete_product_space_item(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath((sid_str, iid_str)): AxumPath<(String, String)>,
) -> Response {
    let sess = match require_gated_api_session(&state, &ctx, &headers, "DELETE /api/product-spaces/{id}/items/{id}", true).await {
        Ok(s) => s,
        Err(res) => return res,
    };
    if !can_community_write(&sess.user.role) || sess.acting {
        return ps_error(ProductSpaceError::Forbidden, None);
    }
    let (Ok(sid), Ok(iid)) = (parse_uuid_v4(&sid_str), parse_uuid_v4(&iid_str)) else {
        return ps_error(ProductSpaceError::NotFound, None);
    };
    let perms = load_user_perms(&state, &sess.user.role).await.unwrap_or_default();
    match state
        .db
        .update_or_delete_space_item_tx(
            sid,
            iid,
            sess.user.id,
            &sess.user.role,
            sess.acting,
            sess.user.team_id,
            &perms,
            true,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
        )
        .await
    {
        Ok(Ok(_)) => {
            let det = json!({ "record_id": iid });
            audit_ps(&state, &ctx, &sess.user, "item.delete", &sid.to_string(), Some(&det));
            (StatusCode::OK, Json(json!({ "ok": true }))).into_response()
        }
        Ok(Err(e)) => ps_error(e, None),
        Err(_) => ps_error(ProductSpaceError::NotFound, None),
    }
}

pub async fn get_product_space_item_download(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath((sid_str, iid_str)): AxumPath<(String, String)>,
) -> Response {
    let sess = match require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "GET /api/product-spaces/{id}/items/{id}/download",
        false,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    let (Ok(sid), Ok(iid)) = (parse_uuid_v4(&sid_str), parse_uuid_v4(&iid_str)) else {
        return ps_error(ProductSpaceError::NotFound, None);
    };
    let Ok(Some(_)) = state.db.find_product_space_for_user(sid, sess.user.id).await else {
        return ps_error(ProductSpaceError::NotFound, None);
    };
    let perms = load_user_perms(&state, &sess.user.role).await.unwrap_or_default();
    let mut rows = state
        .db
        .visible_space_items(
            sess.user.id,
            &sess.user.role,
            sess.user.team_id,
            &perms,
            Some(sid),
            None,
            Some(iid),
            1,
        )
        .await
        .unwrap_or_default();
    let Some(row) = rows.pop() else {
        return ps_error(ProductSpaceError::NotFound, None);
    };
    if row.kind != "file" {
        return ps_error(ProductSpaceError::NotFound, None);
    }
    let Some(fid) = row.file_id else {
        return ps_error(ProductSpaceError::NotFound, None);
    };
    serve_file_download_for_user(&state, &ctx, &sess.user, fid).await
}

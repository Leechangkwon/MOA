use std::collections::{HashMap, HashSet};

use axum::extract::{Extension, Path as AxumPath, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use moa_core::authz::{can_admin, can_read_item, can_upload_at_all, PermissionSpec, LEVEL_PRIVATE, ROLE_GUEST};
use moa_db::access::{AccessItemRow, AccessUserMatch};
use moa_db::audit::AuditInput;
use moa_db::models::UserRow;
use moa_db::Database;
use serde::Deserialize;
use serde_json::json;

use crate::files_handlers::load_user_perms;
use crate::middleware::{require_gated_api_session, RequestContext};
use crate::router::AppState;

const ACCESS_REQUEST_DAILY_MAX: i64 = 20;
const ACCESS_MESSAGE_MAX: usize = 200;

fn json_err(status: StatusCode, msg: &'static str) -> Response {
    (status, Json(json!({ "error": msg }))).into_response()
}

pub(crate) async fn resolve_folder_visibility(
    db: &Database,
    user: &UserRow,
    perms: &[PermissionSpec],
) -> HashMap<i64, (Option<i64>, String, String, bool)> {
    let folders = db.list_folders().await.unwrap_or_default();
    let priv_ids: HashSet<i64> = db
        .visible_private_folder_ids(user.id)
        .await
        .unwrap_or_default()
        .into_iter()
        .collect();
    let mut visible = HashSet::new();
    for f in &folders {
        let ok = if f.access_level == LEVEL_PRIVATE {
            priv_ids.contains(&f.id)
        } else {
            can_read_item(
                &user.role,
                user.id,
                user.team_id,
                perms,
                &f.access_level,
                f.team_id,
                f.created_by,
            )
        };
        if ok {
            visible.insert(f.id);
        }
    }
    Database::build_folder_path_map(&folders, &visible)
}

async fn decide_access_item_read(
    state: &AppState,
    user: &UserRow,
    perms: &[PermissionSpec],
    item: &AccessItemRow,
) -> (bool, &'static str) {
    if item.access_level == LEVEL_PRIVATE {
        let reach = state
            .db
            .private_reach(user.id, &item.item_kind, item.id)
            .await
            .ok()
            .flatten();
        match reach.as_deref() {
            Some("owner") => (true, "owner"),
            Some("write") | Some("view") => (true, "grant"),
            _ if can_admin(&user.role) => (true, "admin_override"),
            _ => (false, "role_not_permitted"),
        }
    } else if can_read_item(
        &user.role,
        user.id,
        user.team_id,
        perms,
        &item.access_level,
        item.team_id,
        item.owner_id,
    ) {
        (true, "role")
    } else {
        (false, "role_not_permitted")
    }
}

fn clean_access_message(raw: Option<&serde_json::Value>) -> Option<String> {
    match raw {
        None | Some(serde_json::Value::Null) => Some(String::new()),
        Some(serde_json::Value::String(s)) => {
            let mut out = String::with_capacity(s.len());
            let mut last_space = false;
            for ch in s.chars() {
                if ch.is_control() || matches!(ch, '\u{2028}' | '\u{2029}' | '\u{FEFF}') {
                    if !last_space {
                        out.push(' ');
                        last_space = true;
                    }
                } else {
                    out.push(ch);
                    last_space = false;
                }
            }
            let trimmed = out.trim().to_string();
            if trimmed.chars().count() > ACCESS_MESSAGE_MAX {
                None
            } else {
                Some(trimmed)
            }
        }
        _ => None,
    }
}

async fn handle_grants_get(
    state: &AppState,
    ctx: &RequestContext,
    headers: &HeaderMap,
    kind: &str,
    key: &str,
) -> Response {
    let route = if kind == "file" {
        "GET /api/files/{id}/grants"
    } else {
        "GET /api/folders/{num}/grants"
    };
    let sess = match require_gated_api_session(state, ctx, headers, route, false).await {
        Ok(s) => s,
        Err(res) => return res,
    };
    let Ok(perms) = load_user_perms(state, &sess.user.role).await else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    };
    let Ok(Some(item)) = state.db.find_access_item(kind, key).await else {
        return if kind == "folder" {
            json_err(StatusCode::FORBIDDEN, "권한이 없습니다")
        } else {
            json_err(StatusCode::NOT_FOUND, "찾을 수 없습니다")
        };
    };

    let (may_read, read_code) = decide_access_item_read(state, &sess.user, &perms, &item).await;
    if !may_read {
        return json_err(StatusCode::FORBIDDEN, "권한이 없습니다");
    }

    let is_priv = item.access_level == LEVEL_PRIVATE;
    let folder_map = resolve_folder_visibility(&state.db, &sess.user, &perms).await;
    let mut chain = Vec::new();
    let mut cur = item.parent_folder_id;
    for _ in 0..6 {
        let Some(fid) = cur else {
            break;
        };
        let Some((parent, _, level, _)) = folder_map.get(&fid) else {
            break;
        };
        if level != LEVEL_PRIVATE {
            break;
        }
        chain.push(fid);
        cur = *parent;
    }

    let rows = state
        .db
        .list_access_grants(kind, item.id, &chain)
        .await
        .unwrap_or_default();
    let grants: Vec<serde_json::Value> = rows
        .into_iter()
        .map(|r| {
            let direct = if kind == "file" {
                r.file_id == Some(item.id)
            } else {
                r.folder_id == Some(item.id)
            };
            let from_id = if direct { None } else { r.folder_id };
            let from_val = from_id.and_then(|fid| {
                folder_map.get(&fid).and_then(|(_, name, _, vis)| {
                    vis.then(|| json!({ "id": fid, "name": name }))
                })
            });
            json!({
                "user": r.user_id,
                "username": r.username,
                "display_name": r.display_name,
                "write": r.can_write,
                "active": r.active,
                "granted_at": r.granted_at.to_rfc3339(),
                "granted_by": r.granted_by,
                "inherited": !direct,
                "from": from_val,
            })
        })
        .collect();

    let manage_reach = if is_priv {
        state
            .db
            .private_reach(sess.user.id, kind, item.id)
            .await
            .ok()
            .flatten()
    } else {
        None
    };
    let can_manage = is_priv && (manage_reach.as_deref() == Some("owner") || can_admin(&sess.user.role));

    let item_id_json = if kind == "file" {
        json!(item.public_id.map(|u| u.to_string()).unwrap_or_default())
    } else {
        json!(item.id)
    };
    (
        StatusCode::OK,
        Json(json!({
            "item": {
                "kind": kind,
                "id": item_id_json,
                "name": item.name,
                "access_level": item.access_level,
            },
            "effective": is_priv,
            "can_manage": can_manage,
            "is_owner": is_priv && read_code == "owner",
            "grants": grants,
        })),
    )
        .into_response()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GrantPostRequest {
    pub user: String,
    #[serde(default)]
    pub write: bool,
}

async fn handle_grants_post(
    state: &AppState,
    ctx: &RequestContext,
    headers: &HeaderMap,
    kind: &str,
    key: &str,
    payload: GrantPostRequest,
) -> Response {
    let route = if kind == "file" {
        "POST /api/files/{id}/grants"
    } else {
        "POST /api/folders/{num}/grants"
    };
    let sess = match require_gated_api_session(state, ctx, headers, route, true).await {
        Ok(s) => s,
        Err(res) => return res,
    };
    if sess.user.role == ROLE_GUEST {
        return json_err(StatusCode::FORBIDDEN, "권한이 없습니다");
    }
    let Ok(perms) = load_user_perms(state, &sess.user.role).await else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    };
    let Ok(Some(item)) = state.db.find_access_item(kind, key).await else {
        return if kind == "folder" {
            json_err(StatusCode::FORBIDDEN, "권한이 없습니다")
        } else {
            json_err(StatusCode::NOT_FOUND, "찾을 수 없습니다")
        };
    };

    let (may_read, _) = decide_access_item_read(state, &sess.user, &perms, &item).await;
    if !may_read {
        return json_err(StatusCode::FORBIDDEN, "권한이 없습니다");
    }
    if item.access_level != LEVEL_PRIVATE {
        return json_err(StatusCode::BAD_REQUEST, "「개인」 등급 항목에만 사람을 지정해 권한을 줄 수 있습니다");
    }

    let reach = state
        .db
        .private_reach(sess.user.id, kind, item.id)
        .await
        .ok()
        .flatten();
    let manage_code = if reach.as_deref() == Some("owner") {
        "owner"
    } else if can_admin(&sess.user.role) {
        "admin_override"
    } else {
        return json_err(StatusCode::FORBIDDEN, "권한이 없습니다");
    };
    if manage_code == "admin_override" && !sess.reauth_fresh {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({ "error": "관리 기능을 쓰려면 비밀번호를 다시 확인해야 합니다", "next": "reauth" })),
        )
            .into_response();
    }

    let grantee = match state.db.find_active_user_by_who(&payload.user).await {
        Ok(AccessUserMatch::Ok(u)) if u.id != item.owner_id => u,
        Ok(AccessUserMatch::Ambiguous) => {
            return json_err(StatusCode::BAD_REQUEST, "같은 이름이 여럿입니다 — 아이디로 적으세요");
        }
        Ok(_) => {
            return json_err(
                StatusCode::BAD_REQUEST,
                "받을 사람을 찾지 못했습니다 — 켜져 있는 계정의 아이디나 이름을 적으세요(주인 자신에게는 줄 수 없습니다)",
            );
        }
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let grantee_perms = load_user_perms(state, &grantee.role).await.unwrap_or_default();
    if payload.write && !can_upload_at_all(&grantee.role, &grantee_perms) {
        return json_err(
            StatusCode::BAD_REQUEST,
            "손님 계정에는 편집 권한을 줄 수 없습니다 — 보기로 주세요",
        );
    }

    match state
        .db
        .upsert_access_grant(kind, item.id, grantee.id, payload.write, sess.user.id)
        .await
    {
        Ok((changed, prev)) => {
            if changed {
                let detail = json!({
                    "granted_by": manage_code,
                    "item_kind": kind,
                    "grantee": grantee.username,
                    "can_write": payload.write,
                    "before": prev.map(|w| json!({ "can_write": w })),
                });
                let _ = state
                    .db
                    .insert_audit_log(
                        &AuditInput {
                            request_id: ctx.request_id,
                            actor_id: Some(sess.user.id),
                            actor_name: Some(&sess.user.username),
                            actor_role: Some(&sess.user.role),
                            action: "grant.add",
                            target_type: Some(if kind == "file" { "file" } else { "folder" }),
                            target_id: Some(item.id),
                            target_name: Some(&item.name),
                            access_level: Some(&item.access_level),
                            result: "allow",
                            reason: None,
                            ip: ctx.client_ip.as_deref(),
                            user_agent: ctx.user_agent.as_deref(),
                            detail: Some(&detail),
                            summary: "개인 항목 접근 권한 부여",
                        },
                        &state.config.audit_log_file,
                    )
                    .await;
            }
            (
                StatusCode::OK,
                Json(json!({
                    "ok": true,
                    "changed": changed,
                    "grant": {
                        "user": grantee.id,
                        "username": grantee.username,
                        "display_name": grantee.display_name,
                        "write": payload.write,
                    }
                })),
            )
                .into_response()
        }
        Err(_) => json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    }
}

async fn handle_grants_delete(
    state: &AppState,
    ctx: &RequestContext,
    headers: &HeaderMap,
    kind: &str,
    key: &str,
    uid: i64,
) -> Response {
    let route = if kind == "file" {
        "DELETE /api/files/{id}/grants/{num}"
    } else {
        "DELETE /api/folders/{num}/grants/{num}"
    };
    let sess = match require_gated_api_session(state, ctx, headers, route, true).await {
        Ok(s) => s,
        Err(res) => return res,
    };
    if sess.user.role == ROLE_GUEST {
        return json_err(StatusCode::FORBIDDEN, "권한이 없습니다");
    }
    let Ok(perms) = load_user_perms(state, &sess.user.role).await else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    };
    let Ok(Some(item)) = state.db.find_access_item(kind, key).await else {
        return if kind == "folder" {
            json_err(StatusCode::FORBIDDEN, "권한이 없습니다")
        } else {
            json_err(StatusCode::NOT_FOUND, "찾을 수 없습니다")
        };
    };

    let (may_read, _) = decide_access_item_read(state, &sess.user, &perms, &item).await;
    if !may_read {
        return json_err(StatusCode::FORBIDDEN, "권한이 없습니다");
    }
    if item.access_level != LEVEL_PRIVATE {
        return json_err(StatusCode::BAD_REQUEST, "「개인」 등급 항목에만 사람을 지정해 권한을 줄 수 있습니다");
    }
    let reach = state
        .db
        .private_reach(sess.user.id, kind, item.id)
        .await
        .ok()
        .flatten();
    let manage_code = if reach.as_deref() == Some("owner") {
        "owner"
    } else if can_admin(&sess.user.role) {
        "admin_override"
    } else {
        return json_err(StatusCode::FORBIDDEN, "권한이 없습니다");
    };
    if manage_code == "admin_override" && !sess.reauth_fresh {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({ "error": "관리 기능을 쓰려면 비밀번호를 다시 확인해야 합니다", "next": "reauth" })),
        )
            .into_response();
    }
    if uid < 1 {
        return json_err(StatusCode::NOT_FOUND, "찾을 수 없습니다");
    }
    match state.db.delete_access_grant(kind, item.id, uid).await {
        Ok(Some((grantee_name, was_write))) => {
            let detail = json!({
                "granted_by": manage_code,
                "item_kind": kind,
                "grantee": grantee_name,
                "can_write": was_write,
            });
            let _ = state
                .db
                .insert_audit_log(
                    &AuditInput {
                        request_id: ctx.request_id,
                        actor_id: Some(sess.user.id),
                        actor_name: Some(&sess.user.username),
                        actor_role: Some(&sess.user.role),
                        action: "grant.remove",
                        target_type: Some(if kind == "file" { "file" } else { "folder" }),
                        target_id: Some(item.id),
                        target_name: Some(&item.name),
                        access_level: Some(&item.access_level),
                        result: "allow",
                        reason: None,
                        ip: ctx.client_ip.as_deref(),
                        user_agent: ctx.user_agent.as_deref(),
                        detail: Some(&detail),
                        summary: "개인 항목 접근 권한 해제",
                    },
                    &state.config.audit_log_file,
                )
                .await;
            (StatusCode::OK, Json(json!({ "ok": true, "removed": true }))).into_response()
        }
        Ok(None) => json_err(StatusCode::NOT_FOUND, "찾을 수 없습니다"),
        Err(_) => json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    }
}

pub async fn get_folder_grants(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
) -> Response {
    handle_grants_get(&state, &ctx, &headers, "folder", &id).await
}

pub async fn post_folder_grant(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    Json(payload): Json<GrantPostRequest>,
) -> Response {
    handle_grants_post(&state, &ctx, &headers, "folder", &id, payload).await
}

pub async fn delete_folder_grant(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath((id, uid)): AxumPath<(String, i64)>,
) -> Response {
    handle_grants_delete(&state, &ctx, &headers, "folder", &id, uid).await
}

pub async fn get_file_grants(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
) -> Response {
    handle_grants_get(&state, &ctx, &headers, "file", &id).await
}

pub async fn post_file_grant(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    Json(payload): Json<GrantPostRequest>,
) -> Response {
    handle_grants_post(&state, &ctx, &headers, "file", &id, payload).await
}

pub async fn delete_file_grant(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath((id, uid)): AxumPath<(String, i64)>,
) -> Response {
    handle_grants_delete(&state, &ctx, &headers, "file", &id, uid).await
}

pub async fn get_access_people(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let sess =
        match require_gated_api_session(&state, &ctx, &headers, "GET /api/access/people", false)
            .await
        {
            Ok(s) => s,
            Err(res) => return res,
        };
    if sess.user.role == ROLE_GUEST {
        return json_err(StatusCode::FORBIDDEN, "권한이 없습니다");
    }
    let query_text: String = q
        .get("q")
        .map(|s| s.trim().chars().take(64).collect())
        .unwrap_or_default();
    let limit = 20i64;
    let candidates = state
        .db
        .people_candidates(&query_text, limit, sess.user.id)
        .await
        .unwrap_or_default();
    let total = candidates.len();
    (
        StatusCode::OK,
        Json(json!({
            "candidates": candidates,
            "total": total,
            "limit": limit,
            "q": query_text,
        })),
    )
        .into_response()
}

pub async fn get_grants_mine(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let sess =
        match require_gated_api_session(&state, &ctx, &headers, "GET /api/grants/mine", false).await
        {
            Ok(s) => s,
            Err(res) => return res,
        };
    let rows = state
        .db
        .list_my_direct_grants(sess.user.id)
        .await
        .unwrap_or_default();
    let mut folders = Vec::new();
    let mut files = Vec::new();
    for r in rows {
        let owner = json!({
            "username": r.owner_username,
            "display_name": r.owner_display_name,
        });
        if let Some(fid) = r.folder_id {
            if r.created_by == Some(sess.user.id) && r.folder_level.as_deref() == Some(LEVEL_PRIVATE)
            {
                continue;
            }
            folders.push(json!({
                "id": fid,
                "name": r.folder_name,
                "write": r.can_write,
                "owner": owner,
                "granted_at": r.granted_at.to_rfc3339(),
            }));
        } else if let Some(pid) = r.public_id {
            files.push(json!({
                "id": pid.to_string(),
                "name": r.original_name,
                "size_bytes": r.size_bytes.unwrap_or(0),
                "scan_status": r.scan_status.unwrap_or_else(|| "clean".to_string()),
                "exec_content": r.exec_content.unwrap_or(false),
                "write": r.can_write,
                "owner": owner,
                "granted_at": r.granted_at.to_rfc3339(),
            }));
        }
    }
    (
        StatusCode::OK,
        Json(json!({ "folders": folders, "files": files })),
    )
        .into_response()
}

pub async fn post_access_request(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Json(raw): Json<serde_json::Value>,
) -> Response {
    let sess =
        match require_gated_api_session(&state, &ctx, &headers, "POST /api/access-requests", true)
            .await
        {
            Ok(s) => s,
            Err(res) => return res,
        };
    let Some(obj) = raw.as_object() else {
        return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다");
    };
    for k in obj.keys() {
        if !matches!(k.as_str(), "file" | "folder" | "write" | "message") {
            return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다");
        }
    }
    let has_file = obj.contains_key("file");
    let has_folder = obj.contains_key("folder");
    if has_file == has_folder {
        return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다");
    }
    let want_write = match obj.get("write") {
        None => false,
        Some(serde_json::Value::Bool(b)) => *b,
        Some(_) => return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다"),
    };
    let Some(message) = clean_access_message(obj.get("message")) else {
        return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다");
    };
    let (kind, key) = if has_file {
        let Some(s) = obj.get("file").and_then(|v| v.as_str()) else {
            return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다");
        };
        if uuid::Uuid::parse_str(s).is_err() {
            return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다");
        }
        ("file", s.to_string())
    } else {
        let key_str = match obj.get("folder") {
            Some(serde_json::Value::Number(n)) if n.as_i64().is_some_and(|v| (1..=999_999_999).contains(&v)) => {
                n.as_i64().unwrap().to_string()
            }
            Some(serde_json::Value::String(s))
                if s.parse::<i64>().is_ok_and(|v| (1..=999_999_999).contains(&v)) =>
            {
                s.clone()
            }
            _ => return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다"),
        };
        ("folder", key_str)
    };

    let perms = load_user_perms(&state, &sess.user.role).await.unwrap_or_default();
    if want_write && !can_upload_at_all(&sess.user.role, &perms) {
        return json_err(StatusCode::BAD_REQUEST, "손님 계정은 보기 권한만 요청할 수 있습니다");
    }

    let used_today = state
        .db
        .count_today_access_requests(sess.user.id)
        .await
        .unwrap_or(0);
    if used_today >= ACCESS_REQUEST_DAILY_MAX {
        return json_err(
            StatusCode::TOO_MANY_REQUESTS,
            "권한 요청은 하루 20건까지 보낼 수 있습니다 — 내일 다시 보내세요",
        );
    }

    let sent_resp = || {
        (
            StatusCode::OK,
            Json(json!({
                "ok": true,
                "sent": true,
                "message": "요청을 보냈습니다 — 주인이 허락하면 알림으로 알려 드립니다",
            })),
        )
            .into_response()
    };

    let Ok(Some(item)) = state.db.find_access_item(kind, &key).await else {
        let _ = state
            .db
            .insert_audit_log(
                &AuditInput {
                    request_id: ctx.request_id,
                    actor_id: Some(sess.user.id),
                    actor_name: Some(&sess.user.username),
                    actor_role: Some(&sess.user.role),
                    action: "access.request",
                    target_type: Some(kind),
                    target_id: None,
                    target_name: None,
                    access_level: None,
                    result: "deny",
                    reason: Some("not_found"),
                    ip: ctx.client_ip.as_deref(),
                    user_agent: ctx.user_agent.as_deref(),
                    detail: Some(&json!({ "item_kind": kind })),
                    summary: "접근 권한 요청 거부 (대상 없음)",
                },
                &state.config.audit_log_file,
            )
            .await;
        return sent_resp();
    };

    if item.access_level != LEVEL_PRIVATE {
        let _ = state
            .db
            .insert_audit_log(
                &AuditInput {
                    request_id: ctx.request_id,
                    actor_id: Some(sess.user.id),
                    actor_name: Some(&sess.user.username),
                    actor_role: Some(&sess.user.role),
                    action: "access.request",
                    target_type: Some(kind),
                    target_id: Some(item.id),
                    target_name: Some(&item.name),
                    access_level: Some(&item.access_level),
                    result: "deny",
                    reason: Some("not_private"),
                    ip: ctx.client_ip.as_deref(),
                    user_agent: ctx.user_agent.as_deref(),
                    detail: Some(&json!({ "item_kind": kind })),
                    summary: "접근 권한 요청 거부 (개인 항목 아님)",
                },
                &state.config.audit_log_file,
            )
            .await;
        return sent_resp();
    }

    let reach = state
        .db
        .private_reach(sess.user.id, kind, item.id)
        .await
        .ok()
        .flatten();
    if matches!(reach.as_deref(), Some("owner") | Some("write"))
        || (reach.as_deref() == Some("view") && !want_write)
    {
        return (
            StatusCode::OK,
            Json(json!({
                "ok": true,
                "already": true,
                "message": "이미 이 항목에 권한이 있습니다",
            })),
        )
            .into_response();
    }

    let host_ids = if item.owner_active {
        vec![item.owner_id]
    } else {
        state.db.list_active_admin_ids().await.unwrap_or_default()
    };

    match state
        .db
        .create_access_request_tx(kind, item.id, sess.user.id, want_write, &message, &host_ids)
        .await
    {
        Ok(Some(req_id)) => {
            let detail = json!({
                "item_kind": kind,
                "request_no": req_id,
                "want_write": want_write,
                "message_len": message.chars().count(),
                "owner_id": item.owner_id,
            });
            let _ = state
                .db
                .insert_audit_log(
                    &AuditInput {
                        request_id: ctx.request_id,
                        actor_id: Some(sess.user.id),
                        actor_name: Some(&sess.user.username),
                        actor_role: Some(&sess.user.role),
                        action: "access.request",
                        target_type: Some(kind),
                        target_id: Some(item.id),
                        target_name: Some(&item.name),
                        access_level: Some(&item.access_level),
                        result: "allow",
                        reason: None,
                        ip: ctx.client_ip.as_deref(),
                        user_agent: ctx.user_agent.as_deref(),
                        detail: Some(&detail),
                        summary: "개인 항목 접근 권한 요청",
                    },
                    &state.config.audit_log_file,
                )
                .await;
            sent_resp()
        }
        Ok(None) => {
            let _ = state
                .db
                .insert_audit_log(
                    &AuditInput {
                        request_id: ctx.request_id,
                        actor_id: Some(sess.user.id),
                        actor_name: Some(&sess.user.username),
                        actor_role: Some(&sess.user.role),
                        action: "access.request",
                        target_type: Some(kind),
                        target_id: Some(item.id),
                        target_name: Some(&item.name),
                        access_level: Some(&item.access_level),
                        result: "deny",
                        reason: Some("duplicate"),
                        ip: ctx.client_ip.as_deref(),
                        user_agent: ctx.user_agent.as_deref(),
                        detail: Some(&json!({ "item_kind": kind })),
                        summary: "접근 권한 중복 요청 무시",
                    },
                    &state.config.audit_log_file,
                )
                .await;
            sent_resp()
        }
        Err(_) => json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    }
}

pub async fn get_access_requests(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let sess =
        match require_gated_api_session(&state, &ctx, &headers, "GET /api/access-requests", false)
            .await
        {
            Ok(s) => s,
            Err(res) => return res,
        };
    let box_kind = match q.get("box").map(String::as_str) {
        Some("out") => "out",
        _ => "in",
    };
    let is_adm = can_admin(&sess.user.role);
    let perms = load_user_perms(&state, &sess.user.role).await.unwrap_or_default();
    let folder_map = resolve_folder_visibility(&state.db, &sess.user, &perms).await;
    let priv_files: HashSet<i64> = state
        .db
        .visible_private_file_ids(sess.user.id)
        .await
        .unwrap_or_default()
        .into_iter()
        .collect();
    let priv_folders: HashSet<i64> = state
        .db
        .visible_private_folder_ids(sess.user.id)
        .await
        .unwrap_or_default()
        .into_iter()
        .collect();

    let rows = state
        .db
        .list_access_requests(sess.user.id, is_adm, box_kind)
        .await
        .unwrap_or_default();
    let mut requests = Vec::new();
    for r in rows {
        let (kind, item_opt) = if let Some(fid) = r.file_id {
            ("file", state.db.find_access_item_by_id("file", fid).await.ok().flatten())
        } else if let Some(did) = r.folder_id {
            ("folder", state.db.find_access_item_by_id("folder", did).await.ok().flatten())
        } else {
            continue;
        };
        if box_kind == "in" && item_opt.is_none() {
            continue;
        }
        let visible = item_opt.as_ref().is_some_and(|it| {
            if it.access_level == LEVEL_PRIVATE {
                if kind == "file" {
                    priv_files.contains(&it.id)
                } else {
                    priv_folders.contains(&it.id)
                }
            } else {
                can_read_item(
                    &sess.user.role,
                    sess.user.id,
                    sess.user.team_id,
                    &perms,
                    &it.access_level,
                    it.team_id,
                    it.owner_id,
                )
            }
        });
        if box_kind == "out" && r.status == "pending" && !visible {
            continue;
        }
        let rq_perms = load_user_perms(&state, &r.rq_role).await.unwrap_or_default();
        let can_rq_write = can_upload_at_all(&r.rq_role, &rq_perms);
        let item_json = if let Some(ref it) = item_opt {
            if visible {
                let path = if kind == "folder" {
                    Database::format_folder_cells(&folder_map, Some(it.id)).1
                } else {
                    None
                };
                json!({
                    "kind": kind,
                    "id": if kind == "file" { json!(r.file_public_id.map(|u| u.to_string())) } else { json!(it.id) },
                    "name": it.name,
                    "access_level": it.access_level,
                    "path": path,
                })
            } else {
                json!({
                    "kind": kind,
                    "id": serde_json::Value::Null,
                    "name": serde_json::Value::Null,
                    "access_level": serde_json::Value::Null,
                    "path": serde_json::Value::Null,
                })
            }
        } else {
            json!({
                "kind": kind,
                "id": serde_json::Value::Null,
                "name": serde_json::Value::Null,
                "access_level": serde_json::Value::Null,
                "path": serde_json::Value::Null,
            })
        };

        requests.push(json!({
            "id": r.id,
            "status": r.status,
            "want_write": r.want_write,
            "message": if box_kind == "in" { json!(r.message) } else { serde_json::Value::Null },
            "created_at": r.created_at.to_rfc3339(),
            "decided_at": r.decided_at.map(|t| t.to_rfc3339()),
            "requester": if box_kind == "in" {
                json!({
                    "username": r.rq_username,
                    "display_name": r.rq_display_name,
                    "active": r.rq_active,
                    "can_write": can_rq_write,
                })
            } else {
                serde_json::Value::Null
            },
            "item": item_json,
        }));
    }

    let pending = state
        .db
        .count_pending_access_requests_for_host(sess.user.id, is_adm)
        .await
        .unwrap_or(0);
    (
        StatusCode::OK,
        Json(json!({
            "box": box_kind,
            "requests": requests,
            "pending": pending,
        })),
    )
        .into_response()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecideAccessRequestPayload {
    pub decision: String,
}

pub async fn post_decide_access_request(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(req_id): AxumPath<i64>,
    Json(payload): Json<DecideAccessRequestPayload>,
) -> Response {
    let sess = match require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "POST /api/access-requests/{num}",
        true,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    if sess.user.role == ROLE_GUEST || req_id < 1 {
        return json_err(StatusCode::NOT_FOUND, "찾을 수 없습니다");
    }
    let Ok(Some(req_row)) = state.db.find_access_request_by_id(req_id).await else {
        return json_err(StatusCode::NOT_FOUND, "찾을 수 없습니다");
    };
    let (kind, item_opt) = if let Some(fid) = req_row.file_id {
        ("file", state.db.find_access_item_by_id("file", fid).await.ok().flatten())
    } else if let Some(did) = req_row.folder_id {
        ("folder", state.db.find_access_item_by_id("folder", did).await.ok().flatten())
    } else {
        ("folder", None)
    };
    let Some(item) = item_opt else {
        return json_err(StatusCode::NOT_FOUND, "찾을 수 없습니다");
    };

    let is_host = if item.owner_active {
        item.owner_id == sess.user.id
    } else {
        can_admin(&sess.user.role)
    };
    if !is_host {
        return json_err(StatusCode::NOT_FOUND, "찾을 수 없습니다");
    }
    if !matches!(
        payload.decision.as_str(),
        "approve_view" | "approve_write" | "reject"
    ) || req_row.status != "pending"
    {
        return json_err(StatusCode::BAD_REQUEST, "요청 값이 올바르지 않습니다");
    }

    let on_behalf = !item.owner_active;
    if on_behalf && !sess.reauth_fresh {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({ "error": "관리 기능을 쓰려면 비밀번호를 다시 확인해야 합니다", "next": "reauth" })),
        )
            .into_response();
    }

    if payload.decision != "reject" {
        if item.access_level != LEVEL_PRIVATE {
            return json_err(StatusCode::BAD_REQUEST, "이 항목은 지워졌거나 이제 「개인」 등급이 아닙니다");
        }
        let write = payload.decision == "approve_write";
        let rq_perms = load_user_perms(&state, &req_row.rq_role).await.unwrap_or_default();
        if !req_row.rq_active || (write && !can_upload_at_all(&req_row.rq_role, &rq_perms)) {
            return json_err(
                StatusCode::BAD_REQUEST,
                if !req_row.rq_active {
                    "받을 사람을 찾지 못했습니다 — 켜져 있는 계정의 아이디나 이름을 적으세요(주인 자신에게는 줄 수 없습니다)"
                } else {
                    "손님 계정에는 편집 권한을 줄 수 없습니다 — 보기로 주세요"
                },
            );
        }
    }

    match state
        .db
        .decide_access_request_tx(
            req_id,
            kind,
            item.id,
            req_row.requester_id,
            sess.user.id,
            &payload.decision,
        )
        .await
    {
        Ok(true) => {
            let new_status = if payload.decision == "reject" {
                "rejected"
            } else {
                "approved"
            };
            let detail = json!({
                "granted_by": if on_behalf { "admin_override" } else { "owner" },
                "item_kind": kind,
                "request_no": req_id,
                "decision": payload.decision,
                "grantee": req_row.rq_username,
            });
            let _ = state
                .db
                .insert_audit_log(
                    &AuditInput {
                        request_id: ctx.request_id,
                        actor_id: Some(sess.user.id),
                        actor_name: Some(&sess.user.username),
                        actor_role: Some(&sess.user.role),
                        action: "access.decide",
                        target_type: Some(kind),
                        target_id: Some(item.id),
                        target_name: Some(&item.name),
                        access_level: Some(&item.access_level),
                        result: "allow",
                        reason: None,
                        ip: ctx.client_ip.as_deref(),
                        user_agent: ctx.user_agent.as_deref(),
                        detail: Some(&detail),
                        summary: "개인 항목 접근 요청 처리",
                    },
                    &state.config.audit_log_file,
                )
                .await;
            (
                StatusCode::OK,
                Json(json!({ "ok": true, "status": new_status })),
            )
                .into_response()
        }
        Ok(false) => json_err(StatusCode::BAD_REQUEST, "이미 처리된 요청입니다"),
        Err(_) => json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    }
}

pub async fn delete_cancel_access_request(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(req_id): AxumPath<i64>,
) -> Response {
    let sess = match require_gated_api_session(
        &state,
        &ctx,
        &headers,
        "DELETE /api/access-requests/{num}",
        true,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    if req_id < 1 {
        return json_err(StatusCode::NOT_FOUND, "찾을 수 없습니다");
    }
    match state.db.cancel_access_request(req_id, sess.user.id).await {
        Ok(true) => (
            StatusCode::OK,
            Json(json!({ "ok": true, "status": "cancelled" })),
        )
            .into_response(),
        Ok(false) => json_err(StatusCode::NOT_FOUND, "찾을 수 없습니다"),
        Err(_) => json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    }
}

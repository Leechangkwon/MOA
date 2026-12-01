use std::collections::{HashMap, HashSet};

use axum::extract::{Extension, Path as AxumPath, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::{json, Map, Value};
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use moa_core::authz::{can_community_write, can_read_item, PermissionSpec};
use moa_core::RequestContext;
use moa_db::models::UserRow;

use crate::authz::{self, AuthUser, SuggestionRow};
use crate::context::{audit_community, json_err, parse_uuid_str, require_community, CommunityState};
use crate::doc;
use crate::save_doc::{community_save_doc_in_tx, SaveDocInput, SaveDocOptions};
use crate::shared_sql::{
    community_link_titles, community_page_row, community_page_row_nodoc, community_page_row_sql,
    effective_share_viewer_id, load_user_permissions, PageRow,
};

const COMMUNITY_DOC_STAGE: i32 = 10;
pub const SUGGESTION_MAX_OPS: usize = 50;
pub const SUGGESTION_MAX_BYTES: usize = 1_048_576;

const TEXT_TYPES: &[&str] = &[
    "paragraph",
    "heading",
    "bulleted",
    "numbered",
    "to_do",
    "quote",
    "callout",
    "code",
    "divider",
    "toc",
    "toggle",
    "table",
    "column_list",
    "column",
];

// ─────────────────────────────────────────────────────────────────────────────
// Pure Suggestion Validation / Application (port of src/community/Suggestion.php)
// ─────────────────────────────────────────────────────────────────────────────

#[derive(Debug, Clone)]
pub struct PreparedSuggestion {
    pub ops: Vec<Value>,
    pub base_blocks: Map<String, Value>,
    pub doc: Value,
}

#[derive(Debug, Clone)]
pub struct SuggestionPrepareError {
    pub reason: &'static str,
    pub errors: Vec<doc::ValidationError>,
}

/// Collects all blocks with string `id` into a flat lookup map.
pub fn suggestion_blocks(doc_val: &Value) -> HashMap<String, Value> {
    fn walk(list: &[Value], out: &mut HashMap<String, Value>) {
        for block in list {
            let Some(obj) = block.as_object() else {
                continue;
            };
            if let Some(id) = obj.get("id").and_then(Value::as_str) {
                out.insert(id.to_string(), block.clone());
            }
            if let Some(children) = obj.get("children").and_then(Value::as_array) {
                walk(children, out);
            }
        }
    }
    let mut out = HashMap::new();
    if let Some(blocks) = doc_val.get("blocks").and_then(Value::as_array) {
        walk(blocks, &mut out);
    }
    out
}

/// Compares two JSON values ignoring object key ordering while keeping array order & scalar types.
pub fn suggestion_same(a: &Value, b: &Value) -> bool {
    a == b
}

/// Returns true iff any touched base block was deleted or modified since the proposal was created.
pub fn suggestion_stale(doc_val: &Value, base_blocks: &Map<String, Value>) -> bool {
    let current = suggestion_blocks(doc_val);
    for (id, before) in base_blocks {
        match current.get(id) {
            Some(cur) if suggestion_same(before, cur) => {}
            _ => return true,
        }
    }
    false
}

fn suggestion_block_allowed(block: &Value, original: &HashMap<String, Value>) -> bool {
    let Some(obj) = block.as_object() else {
        return false;
    };
    let Some(btype) = obj.get("type").and_then(Value::as_str) else {
        return false;
    };
    if !TEXT_TYPES.contains(&btype) {
        return false;
    }
    if btype == "to_do" {
        let bid = obj.get("id").and_then(Value::as_str).unwrap_or("");
        let expected = original
            .get(bid)
            .and_then(Value::as_object)
            .filter(|o| o.get("type").and_then(Value::as_str) == Some("to_do"))
            .and_then(|o| o.get("checked"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if obj.get("checked").and_then(Value::as_bool) != Some(expected) {
            return false;
        }
    }
    if let Some(children) = obj.get("children") {
        let Some(arr) = children.as_array() else {
            return false;
        };
        for child in arr {
            if !suggestion_block_allowed(child, original) {
                return false;
            }
        }
    }
    true
}

/// Validates and prepares suggestion ops against `doc_val`, assigning fresh UUIDv4 IDs to inserted blocks.
pub fn suggestion_prepare(
    doc_val: &Value,
    raw_ops: &Value,
    stage: i32,
) -> Result<PreparedSuggestion, SuggestionPrepareError> {
    let fail = |reason: &'static str, errors: Vec<doc::ValidationError>| {
        Err(SuggestionPrepareError { reason, errors })
    };

    let Some(raw_arr) = raw_ops.as_array() else {
        return fail("invalid_ops", Vec::new());
    };
    if raw_arr.is_empty() || raw_arr.len() > SUGGESTION_MAX_OPS {
        return fail("invalid_ops", Vec::new());
    }

    let original = suggestion_blocks(doc_val);
    let mut changed: HashSet<String> = HashSet::new();
    let mut ops: Vec<Value> = Vec::with_capacity(raw_arr.len());
    let mut base: Map<String, Value> = Map::new();

    for op in raw_arr {
        let Some(op_obj) = op.as_object() else {
            return fail("invalid_ops", Vec::new());
        };
        let Some(kind) = op_obj.get("op").and_then(Value::as_str) else {
            return fail("invalid_ops", Vec::new());
        };
        if !matches!(kind, "replace" | "insert_after" | "delete") {
            return fail("invalid_ops", Vec::new());
        }
        let Some(id_val) = op_obj.get("block_id") else {
            return fail("invalid_ops", Vec::new());
        };
        let expected_keys: &[&str] = if kind == "delete" {
            &["op", "block_id"]
        } else {
            &["op", "block_id", "block"]
        };
        if op_obj.len() != expected_keys.len()
            || !expected_keys.iter().all(|k| op_obj.contains_key(*k))
        {
            return fail("invalid_ops", Vec::new());
        }

        let block_id_opt: Option<&str> = if id_val.is_null() && kind == "insert_after" {
            None
        } else if let Some(s) = id_val.as_str() {
            if !original.contains_key(s) {
                return fail("invalid_ops", Vec::new());
            }
            Some(s)
        } else {
            return fail("invalid_ops", Vec::new());
        };

        if kind != "insert_after" {
            let Some(bid) = block_id_opt else {
                return fail("invalid_ops", Vec::new());
            };
            if !changed.insert(bid.to_string()) {
                return fail("duplicate_block", Vec::new());
            }
        }

        if let Some(bid) = block_id_opt {
            if let Some(orig_block) = original.get(bid) {
                base.insert(bid.to_string(), orig_block.clone());
            }
        }

        let mut clean_op = op_obj.clone();
        if kind != "delete" {
            let Some(block_val) = op_obj.get("block") else {
                return fail("invalid_ops", Vec::new());
            };
            if !block_val.is_object() {
                return fail("invalid_ops", Vec::new());
            }
            if kind == "replace" {
                let block_id_in_block = block_val.get("id").and_then(Value::as_str);
                if block_id_in_block != block_id_opt {
                    return fail("invalid_ops", Vec::new());
                }
            }
            let final_block = if kind == "insert_after" {
                let fresh = doc::fresh_ids(&json!({ "schema": 1, "blocks": [block_val] }));
                fresh
                    .get("blocks")
                    .and_then(Value::as_array)
                    .and_then(|a| a.first())
                    .cloned()
                    .unwrap_or_else(|| block_val.clone())
            } else {
                block_val.clone()
            };

            let empty_orig = HashMap::new();
            let check_orig = if kind == "insert_after" {
                &empty_orig
            } else {
                &original
            };
            if !suggestion_block_allowed(&final_block, check_orig) {
                return fail("suggestion_block_not_allowed", Vec::new());
            }
            clean_op.insert("block".to_string(), final_block);
        }

        ops.push(Value::Object(clean_op));
    }

    let Ok(result) = suggestion_apply(doc_val, &ops) else {
        return fail("invalid_ops", Vec::new());
    };

    let valid = doc::validate_doc(&result, stage);
    if !valid.ok {
        return fail("invalid_doc", valid.errors);
    }

    let ops_bytes = serde_json::to_vec(&ops).map(|v| v.len()).unwrap_or(usize::MAX);
    let base_bytes = serde_json::to_vec(&Value::Object(base.clone()))
        .map(|v| v.len())
        .unwrap_or(usize::MAX);
    if ops_bytes.saturating_add(base_bytes) > SUGGESTION_MAX_BYTES {
        return fail("suggestion_too_large", Vec::new());
    }

    Ok(PreparedSuggestion {
        ops,
        base_blocks: base,
        doc: result,
    })
}

/// Applies validated proposal operations onto `doc_val`.
pub fn suggestion_apply(doc_val: &Value, ops: &[Value]) -> Result<Value, &'static str> {
    fn walk_apply(
        list: Vec<Value>,
        target_id: &str,
        kind: &str,
        new_block: Option<&Value>,
        found: &mut bool,
    ) -> Vec<Value> {
        let mut out = Vec::with_capacity(list.len());
        for mut block in list {
            let bid = block
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            if bid == target_id {
                *found = true;
                match kind {
                    "replace" => {
                        if let Some(nb) = new_block {
                            out.push(nb.clone());
                        }
                    }
                    "insert_after" => {
                        out.push(block);
                        if let Some(nb) = new_block {
                            out.push(nb.clone());
                        }
                    }
                    _ => {} // delete
                }
            } else {
                if let Some(obj) = block.as_object_mut() {
                    if let Some(ch) = obj.remove("children") {
                        if let Some(ch_arr) = ch.as_array() {
                            let next_ch =
                                walk_apply(ch_arr.clone(), target_id, kind, new_block, found);
                            obj.insert("children".to_string(), Value::Array(next_ch));
                        } else {
                            obj.insert("children".to_string(), ch);
                        }
                    }
                }
                out.push(block);
            }
        }
        out
    }

    let mut current = doc_val.clone();
    for op in ops {
        let kind = op.get("op").and_then(Value::as_str).unwrap_or("");
        let block_id_val = op.get("block_id").unwrap_or(&Value::Null);
        let new_block = op.get("block");

        let Some(root_obj) = current.as_object_mut() else {
            return Err("missing_block");
        };
        let blocks_arr = root_obj
            .get("blocks")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();

        if kind == "insert_after" && block_id_val.is_null() {
            let mut next = Vec::with_capacity(blocks_arr.len() + 1);
            if let Some(nb) = new_block {
                next.push(nb.clone());
            }
            next.extend(blocks_arr);
            root_obj.insert("blocks".to_string(), Value::Array(next));
            continue;
        }

        let Some(target_id) = block_id_val.as_str() else {
            return Err("missing_block");
        };
        let mut found = false;
        let next = walk_apply(blocks_arr, target_id, kind, new_block, &mut found);
        if !found {
            return Err("missing_block");
        }
        root_obj.insert("blocks".to_string(), Value::Array(next));
    }

    Ok(current)
}

// ─────────────────────────────────────────────────────────────────────────────
// Helpers (port of src/community/suggestion_helpers.php)
// ─────────────────────────────────────────────────────────────────────────────

fn target_title(title: &str) -> String {
    title.chars().take(30).collect()
}

fn person_label(display_name: Option<&str>, username: &str) -> String {
    match display_name.map(str::trim).filter(|s| !s.is_empty()) {
        Some(dn) => format!("{dn} ({username})"),
        None => username.to_string(),
    }
}

fn to_authz_page(row: &PageRow) -> authz::PageRow {
    authz::PageRow {
        id: row.id,
        space_id: row.space_id,
        space_kind: row.space_kind.clone(),
        space_owner_user_id: row.space_owner_user_id,
        space_team_id: row.space_team_id,
        space_owner_team_id: row.owner_team_id,
        space_access_level: Some(row.space_access_level.clone()),
        space_is_active: row.space_is_active,
        space_board_kind: row.space_board_kind.clone().unwrap_or_default(),
        space_area: row.space_area.clone(),
        author_id: row.author_id,
        visibility: row.visibility.clone(),
        published_from: row.published_from.clone(),
        published_at: row.published_at,
        published_board_id: row.published_board_id,
        pub_kind: row.pub_kind.clone(),
        pub_access_level: row.pub_access_level.clone(),
        pub_team_id: row.pub_team_id,
        pub_is_active: row.pub_is_active.unwrap_or(false),
        pub_board_kind: row.pub_board_kind.clone(),
        pub_area: row.pub_area.clone(),
        deleted_at: row.deleted_at,
        hidden_at: row.hidden_at,
        purged_at: row.purged_at,
        share_level: row.share_level.clone(),
        share_user_id: row.share_user_id,
        database_id: row.database_id,
        dbself_public_id: row.db_self_public_id.map(|u| u.to_string()),
        dbself_purpose: row.db_self_purpose.clone(),
        form_view_id: row.form_view_id.clone(),
        form_direct_share: row.form_direct_share,
        web_publish_allowed: row.web_publish_allowed,
        ai_excluded: false,
        ai_allowed_version: row.ai_allowed_version.map(|v| v as i64),
        doc_version: row.doc_version as i64,
        ..Default::default()
    }
}

fn suggestion_fail_response(reason: &str, status: StatusCode, extra: Option<Value>) -> Response {
    let msg = match status {
        StatusCode::NOT_FOUND => authz::MSG_NOT_FOUND,
        StatusCode::FORBIDDEN => authz::MSG_FORBIDDEN,
        _ => match reason {
            "can_edit" => "고칠 수 있는 페이지는 직접 편집해 주세요.",
            "board_inactive" => "보관 중인 게시판에는 제안할 수 없습니다.",
            "suggestion_block_not_allowed" => {
                "제안에는 글 블록만 넣을 수 있고 할 일의 체크 상태는 바꿀 수 없습니다."
            }
            "suggestion_stale" => {
                "그 사이 이 블록이 바뀌었습니다. 새로 불러와 다시 제안해 주세요."
            }
            "already_decided" => "이미 처리한 제안입니다.",
            "suggestion_limit" => "열린 제안 수가 한도에 도달했습니다.",
            "version_conflict" => "다른 곳에서 먼저 저장되었습니다. 다시 불러와 주세요.",
            "suggestion_too_large" => "제안 내용이 너무 큽니다.",
            _ => "요청이 올바르지 않습니다",
        },
    };
    let mut obj = Map::new();
    obj.insert("error".to_string(), json!(msg));
    obj.insert("reason".to_string(), json!(reason));
    if let Some(Value::Object(ex)) = extra {
        for (k, v) in ex {
            obj.insert(k, v);
        }
    }
    (status, Json(Value::Object(obj))).into_response()
}

fn clean_suggestion_note(raw: Option<&str>) -> Result<Option<String>, Response> {
    let Some(s) = raw else {
        return Ok(None);
    };
    if s.chars().count() > 500
        || s.chars()
            .any(|c| c.is_control() && c != '\n' && c != '\r' && c != '\t')
    {
        return Err(suggestion_fail_response(
            "invalid_note",
            StatusCode::BAD_REQUEST,
            None,
        ));
    }
    let trimmed = s.trim();
    if trimmed.is_empty() {
        Ok(None)
    } else {
        Ok(Some(trimmed.to_string()))
    }
}

async fn form_identity_hidden(pool: &PgPool, viewer: &UserRow, row: &PageRow) -> bool {
    if row.form_anonymous != Some(true) {
        return false;
    }
    let Some(db_page_uuid) = row.db_row_page_public_id else {
        return true;
    };
    let Ok(Some(db_page)) = community_page_row_nodoc(pool, db_page_uuid, viewer).await else {
        return true;
    };
    let auth_u = AuthUser::from(viewer);
    let auth_db = to_authz_page(&db_page);
    !authz::can_see_form_identity(&auth_u, &auth_db)
}

fn form_redact_metadata(val: Value) -> Value {
    const REDACT_KEYS: &[&str] = &[
        "by",
        "by_display_name",
        "author",
        "author_id",
        "author_name",
        "author_display_name",
        "last_edited_by",
        "last_edited_by_name",
        "last_edited_by_display_name",
        "writer",
        "accepted_by",
        "decided_by",
        "actor",
        "actor_id",
        "actor_name",
        "actor_display_name",
        "editors",
    ];
    const SKIP_KEYS: &[&str] = &["doc", "values", "properties", "mention_labels"];
    match val {
        Value::Array(arr) => Value::Array(arr.into_iter().map(form_redact_metadata).collect()),
        Value::Object(map) => {
            let mut out = Map::with_capacity(map.len());
            for (k, v) in map {
                if REDACT_KEYS.contains(&k.as_str()) {
                    if k == "editors" {
                        out.insert(k, Value::Array(Vec::new()));
                    } else if k == "by" {
                        out.insert(k, Value::String("익명 응답".to_string()));
                    } else {
                        out.insert(k, Value::Null);
                    }
                } else if (v.is_array() || v.is_object()) && !SKIP_KEYS.contains(&k.as_str()) {
                    out.insert(k, form_redact_metadata(v));
                } else {
                    out.insert(k, v);
                }
            }
            Value::Object(out)
        }
        other => other,
    }
}

#[derive(Debug, sqlx::FromRow)]
struct FullSuggestionRow {
    id: i64,
    public_id: Uuid,
    #[allow(dead_code)]
    page_id: i64,
    author_id: i64,
    ops: Value,
    base_blocks: Value,
    note: Option<String>,
    status: String,
    decided_at: Option<DateTime<Utc>>,
    decision_note: Option<String>,
    applied_version: Option<i32>,
    created_at: DateTime<Utc>,
    page_public_id: Uuid,
    author_name: String,
    author_display: Option<String>,
    decided_name: Option<String>,
    decided_display: Option<String>,
}

async fn load_suggestion_row<'e, E>(
    ex: E,
    public_id: Uuid,
) -> Result<Option<FullSuggestionRow>, sqlx::Error>
where
    E: sqlx::Executor<'e, Database = Postgres>,
{
    sqlx::query_as::<_, FullSuggestionRow>(
        "SELECT s.id, s.public_id, s.page_id, s.author_id, s.ops, s.base_blocks, s.note, \
                s.status, s.decided_at, s.decision_note, s.applied_version, s.created_at, \
                p.public_id AS page_public_id, \
                a.username AS author_name, a.display_name AS author_display, \
                d.username AS decided_name, d.display_name AS decided_display \
           FROM community.page_suggestions s \
           JOIN community.pages p ON p.id = s.page_id \
           JOIN public.users a ON a.id = s.author_id \
           LEFT JOIN public.users d ON d.id = s.decided_by \
          WHERE s.public_id = $1",
    )
    .bind(public_id)
    .fetch_optional(ex)
    .await
}

async fn load_suggestion_page_in_tx(
    tx: &mut Transaction<'_, Postgres>,
    public_id: Uuid,
    viewer: &UserRow,
    perms: &[PermissionSpec],
    lock: bool,
) -> Result<PageRow, Response> {
    let sql = format!(
        "{} WHERE p.public_id = $2 AND p.deleted_at IS NULL",
        community_page_row_sql(true)
    );
    let mut row = match sqlx::query_as::<_, PageRow>(&sql)
        .bind(effective_share_viewer_id(viewer))
        .bind(public_id)
        .fetch_optional(&mut **tx)
        .await
    {
        Ok(r) => r,
        Err(_) => return Err(json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류")),
    };
    if let Some(ref r) = row {
        if lock {
            if sqlx::query("SELECT 1 FROM community.pages WHERE id = $1 FOR NO KEY UPDATE")
                .bind(r.id)
                .execute(&mut **tx)
                .await
                .is_err()
            {
                return Err(json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"));
            }
            row = match sqlx::query_as::<_, PageRow>(&sql)
                .bind(effective_share_viewer_id(viewer))
                .bind(public_id)
                .fetch_optional(&mut **tx)
                .await
            {
                Ok(r2) => r2,
                Err(_) => return Err(json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류")),
            };
        }
    }
    let Some(r) = row else {
        return Err(suggestion_fail_response(
            "not_found",
            StatusCode::NOT_FOUND,
            None,
        ));
    };
    let auth_u = AuthUser::from(viewer);
    let auth_row = to_authz_page(&r);
    if !authz::decide_page_read(&auth_u, &auth_row, perms).0 {
        return Err(suggestion_fail_response(
            "not_found",
            StatusCode::NOT_FOUND,
            None,
        ));
    }
    Ok(r)
}

async fn build_suggestion_summary(
    pool: &PgPool,
    s: &FullSuggestionRow,
    page: Option<&PageRow>,
    user: &UserRow,
    perms: &[PermissionSpec],
) -> Value {
    let auth_u = AuthUser::from(user);
    let auth_page = page.map(to_authz_page);
    let visible = auth_page
        .as_ref()
        .is_some_and(|ap| authz::decide_page_read(&auth_u, ap, perms).0);
    let sug_auth = SuggestionRow {
        id: s.id,
        author_id: s.author_id,
    };
    let can_view = visible
        && auth_page
            .as_ref()
            .is_some_and(|ap| authz::decide_suggestion_view(&auth_u, ap, &sug_auth, perms).0);
    let can_withdraw = visible && s.status == "open" && s.author_id == user.id;

    let mut summary = json!({
        "id": s.public_id.to_string(),
        "status": s.status,
        "at": s.created_at,
        "page": if visible {
            page.map(|p| json!({ "id": p.public_id.to_string(), "title": p.title }))
        } else {
            None
        },
        "page_title": if visible {
            page.map(|p| p.title.as_str()).unwrap_or("볼 수 없는 페이지")
        } else {
            "볼 수 없는 페이지"
        },
        "author": { "username": s.author_name, "display_name": s.author_display },
        "decided_by": s.decided_name.as_ref().map(|dn| json!({ "username": dn, "display_name": s.decided_display })),
        "decided_at": s.decided_at,
        "decision_note": if visible { s.decision_note.as_ref() } else { None },
        "note": if visible { s.note.as_ref() } else { None },
        "applied_version": s.applied_version,
        "can_view": can_view,
        "can_withdraw": can_withdraw,
    });

    if let Some(p) = page {
        if form_identity_hidden(pool, user, p).await {
            summary = form_redact_metadata(summary);
        }
    }
    summary
}

async fn notify_suggestion(
    pool: &PgPool,
    recipient_id: i64,
    kind: &str,
    page_public_id: Uuid,
    actor_id: i64,
) {
    if recipient_id == actor_id || recipient_id <= 0 {
        return;
    }
    let Ok(Some(target)) = sqlx::query_as::<_, UserRow>(
        "SELECT id, username, password_hash, role, team_id, is_active, failed_count, \
                locked_until, created_at, expires_at, mfa_secret, mfa_enabled, mfa_last_step, \
                updated_at, must_change_password, mfa_setup_required, mfa_recovery_required, \
                password_changed_at, temp_password_issued_at, display_name, high_contrast, \
                invited_account \
           FROM public.users WHERE id = $1",
    )
    .bind(recipient_id)
    .fetch_optional(pool)
    .await
    else {
        return;
    };
    let Ok(Some(page_for_target)) = community_page_row(pool, page_public_id, &target).await else {
        return;
    };
    let t_auth = AuthUser::from(&target);
    let p_auth = to_authz_page(&page_for_target);
    let perms = load_user_permissions(pool, &target.role)
        .await
        .unwrap_or_default();
    if !authz::decide_mention_target(Some(&t_auth), &p_auth, &perms).0 {
        return;
    }
    let _ = sqlx::query(
        "INSERT INTO community.notifications (user_id, kind, page_id, comment_id, actor_id) \
         VALUES ($1, $2, $3, NULL, $4)",
    )
    .bind(recipient_id)
    .bind(kind)
    .bind(page_for_target.id)
    .bind(actor_id)
    .execute(pool)
    .await;
}

// ─────────────────────────────────────────────────────────────────────────────
// 1. suggestions_create (POST /api/pages/{id}/suggestions)
// ─────────────────────────────────────────────────────────────────────────────

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateSuggestionBody {
    pub base_version: i32,
    pub ops: Value,
    pub note: Option<String>,
}

/// Creates a block-level edit proposal on a read-only page (`POST /api/pages/{id}/suggestions`).
pub async fn suggestions_create(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(id_str): AxumPath<String>,
    Json(body): Json<CreateSuggestionBody>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.write",
        "POST /api/pages/{id}/suggestions",
        false,
        true,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let Some(page_uuid) = parse_uuid_str(&id_str) else {
        return json_err(StatusCode::NOT_FOUND, authz::MSG_NOT_FOUND);
    };
    let note = match clean_suggestion_note(body.note.as_deref()) {
        Ok(n) => n,
        Err(resp) => return resp,
    };

    let pool = state.db.pool();
    let perms = match load_user_permissions(pool, &session.user.role).await {
        Ok(p) => p,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let mut tx = match pool.begin().await {
        Ok(t) => t,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let lock_uid = (session.user.id % 2_147_483_647) as i32;
    if sqlx::query("SELECT pg_advisory_xact_lock(1046, $1)")
        .bind(lock_uid)
        .execute(&mut *tx)
        .await
        .is_err()
    {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    let page = match load_suggestion_page_in_tx(&mut tx, page_uuid, &session.user, &perms, true).await
    {
        Ok(p) => p,
        Err(resp) => {
            let _ = tx.rollback().await;
            return resp;
        }
    };

    let auth_u = AuthUser::from(&session.user);
    let auth_page = to_authz_page(&page);
    let (ok, reason) = authz::decide_suggestion_create(&auth_u, &auth_page, &perms);
    if !ok {
        let _ = tx.rollback().await;
        let status = if matches!(reason, "can_edit" | "board_inactive") {
            StatusCode::BAD_REQUEST
        } else {
            StatusCode::FORBIDDEN
        };
        return suggestion_fail_response(reason, status, None);
    }

    if body.base_version != page.doc_version {
        let _ = tx.rollback().await;
        return suggestion_fail_response(
            "version_conflict",
            StatusCode::CONFLICT,
            Some(json!({ "current_version": page.doc_version })),
        );
    }

    #[derive(sqlx::FromRow)]
    struct LimitCounts {
        page_count: i64,
        own_page_count: i64,
        author_count: i64,
    }
    let limits = match sqlx::query_as::<_, LimitCounts>(
        "SELECT count(*) FILTER (WHERE page_id = $1)::bigint AS page_count, \
                count(*) FILTER (WHERE page_id = $1 AND author_id = $2)::bigint AS own_page_count, \
                count(*) FILTER (WHERE author_id = $2)::bigint AS author_count \
           FROM community.page_suggestions \
          WHERE status = 'open' AND (page_id = $1 OR author_id = $2)",
    )
    .bind(page.id)
    .bind(session.user.id)
    .fetch_one(&mut *tx)
    .await
    {
        Ok(l) => l,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    if limits.page_count >= 50 || limits.own_page_count >= 5 || limits.author_count >= 100 {
        let _ = tx.rollback().await;
        return suggestion_fail_response("suggestion_limit", StatusCode::BAD_REQUEST, None);
    }

    let empty_doc = json!({ "schema": 1, "blocks": [] });
    let cur_doc = page.doc.as_ref().unwrap_or(&empty_doc);
    let prepared = match suggestion_prepare(cur_doc, &body.ops, COMMUNITY_DOC_STAGE) {
        Ok(p) => p,
        Err(err) => {
            let _ = tx.rollback().await;
            return suggestion_fail_response(
                err.reason,
                StatusCode::BAD_REQUEST,
                Some(json!({ "errors": err.errors })),
            );
        }
    };

    let ops_val = Value::Array(prepared.ops);
    let base_val = Value::Object(prepared.base_blocks);

    let db_bytes: i64 = sqlx::query_scalar(
        "SELECT (octet_length($1::jsonb::text) + octet_length($2::jsonb::text))::bigint",
    )
    .bind(&ops_val)
    .bind(&base_val)
    .fetch_one(&mut *tx)
    .await
    .unwrap_or(i64::MAX);
    if db_bytes > SUGGESTION_MAX_BYTES as i64 {
        let _ = tx.rollback().await;
        return suggestion_fail_response("suggestion_too_large", StatusCode::BAD_REQUEST, None);
    }

    let sug_uuid = Uuid::new_v4();
    if sqlx::query(
        "INSERT INTO community.page_suggestions \
            (public_id, page_id, author_id, base_version, ops, base_blocks, note) \
         VALUES ($1, $2, $3, $4, $5, $6, $7)",
    )
    .bind(sug_uuid)
    .bind(page.id)
    .bind(session.user.id)
    .bind(body.base_version)
    .bind(&ops_val)
    .bind(&base_val)
    .bind(&note)
    .execute(&mut *tx)
    .await
    .is_err()
    {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    if tx.commit().await.is_err() {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    let recipient = if page.space_kind == "personal" {
        page.space_owner_user_id.unwrap_or(0)
    } else {
        page.author_id.unwrap_or(0)
    };
    notify_suggestion(pool, recipient, "suggestion_new", page.public_id, session.user.id).await;

    let page_title = target_title(&page.title);
    let det = json!({ "suggestion_id": sug_uuid.to_string() });
    audit_community(
        &state,
        &ctx,
        Some(&session.user),
        "suggestion.create",
        Some("page"),
        Some(page.id),
        Some(&page_title),
        "allow",
        None,
        Some(&det),
        "편집 제안 생성",
    )
    .await;

    (
        StatusCode::CREATED,
        Json(json!({ "id": sug_uuid.to_string() })),
    )
        .into_response()
}

// ─────────────────────────────────────────────────────────────────────────────
// 2 & 7. suggestions_list & me_suggestions
// ─────────────────────────────────────────────────────────────────────────────

#[derive(Debug, Deserialize)]
pub struct SuggestionsListQuery {
    pub status: Option<String>,
    pub after: Option<String>,
}

async fn handle_suggestions_list(
    state: CommunityState,
    session_user: UserRow,
    page_uuid: Option<Uuid>,
    query: SuggestionsListQuery,
) -> Response {
    let pool = state.db.pool();
    let perms = match load_user_permissions(pool, &session_user.role).await {
        Ok(p) => p,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let page = if let Some(pid) = page_uuid {
        let p = match community_page_row_nodoc(pool, pid, &session_user).await {
            Ok(Some(r)) => r,
            Ok(None) => return suggestion_fail_response("not_found", StatusCode::NOT_FOUND, None),
            Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
        };
        let auth_u = AuthUser::from(&session_user);
        let auth_p = to_authz_page(&p);
        if !authz::decide_page_read(&auth_u, &auth_p, &perms).0 {
            return suggestion_fail_response("not_found", StatusCode::NOT_FOUND, None);
        }
        Some(p)
    } else {
        None
    };

    let status_filter = query
        .status
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if let Some(st) = status_filter {
        if !matches!(st, "open" | "accepted" | "rejected" | "stale" | "withdrawn") {
            return suggestion_fail_response("invalid_status", StatusCode::BAD_REQUEST, None);
        }
    }

    let after_cursor: Option<i64> = match query
        .after
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        None => None,
        Some(raw) => {
            if raw.len() > 18 || !raw.bytes().all(|b| b.is_ascii_digit()) {
                return suggestion_fail_response("invalid_cursor", StatusCode::BAD_REQUEST, None);
            }
            match raw.parse::<i64>() {
                Ok(n) => Some(n),
                Err(_) => {
                    return suggestion_fail_response(
                        "invalid_cursor",
                        StatusCode::BAD_REQUEST,
                        None,
                    )
                }
            }
        }
    };

    let auth_u = AuthUser::from(&session_user);
    let editor = page
        .as_ref()
        .is_some_and(|p| authz::decide_suggestion_decide(&auth_u, &to_authz_page(p), &perms).0);

    let all_pages = page.is_none();
    let target_page_id = page.as_ref().map_or(0, |p| p.id);

    let rows = match sqlx::query_as::<_, FullSuggestionRow>(
        "SELECT s.id, s.public_id, s.page_id, s.author_id, s.ops, s.base_blocks, s.note, \
                s.status, s.decided_at, s.decision_note, s.applied_version, s.created_at, \
                p.public_id AS page_public_id, \
                a.username AS author_name, a.display_name AS author_display, \
                d.username AS decided_name, d.display_name AS decided_display \
           FROM community.page_suggestions s \
           JOIN community.pages p ON p.id = s.page_id \
           JOIN public.users a ON a.id = s.author_id \
           LEFT JOIN public.users d ON d.id = s.decided_by \
          WHERE ($1 OR s.page_id = $2) \
            AND ($3 OR s.author_id = $4) \
            AND ($5::text IS NULL OR s.status = $5) \
            AND ($6::bigint IS NULL OR s.id < $6) \
          ORDER BY s.id DESC LIMIT 100",
    )
    .bind(all_pages)
    .bind(target_page_id)
    .bind(editor)
    .bind(session_user.id)
    .bind(status_filter)
    .bind(after_cursor)
    .fetch_all(pool)
    .await
    {
        Ok(r) => r,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let next_after = if rows.len() == 100 {
        rows.last().map(|r| r.id.to_string())
    } else {
        None
    };

    let mut items = Vec::with_capacity(rows.len());
    for s in &rows {
        let row_ref = if let Some(ref p) = page {
            Some(p.clone())
        } else {
            community_page_row_nodoc(pool, s.page_public_id, &session_user)
                .await
                .ok()
                .flatten()
        };
        items.push(build_suggestion_summary(pool, s, row_ref.as_ref(), &session_user, &perms).await);
    }

    (
        StatusCode::OK,
        Json(json!({
            "suggestions": items,
            "next_after": next_after,
        })),
    )
        .into_response()
}

/// Lists proposals on a specific page (`GET /api/pages/{id}/suggestions`).
pub async fn suggestions_list(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(id_str): AxumPath<String>,
    Query(query): Query<SuggestionsListQuery>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.read",
        "GET /api/pages/{id}/suggestions",
        false,
        false,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let Some(page_uuid) = parse_uuid_str(&id_str) else {
        return json_err(StatusCode::NOT_FOUND, authz::MSG_NOT_FOUND);
    };
    handle_suggestions_list(state, session.user, Some(page_uuid), query).await
}

/// Lists proposals authored by the current user (`GET /api/me/suggestions`).
pub async fn me_suggestions(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Query(query): Query<SuggestionsListQuery>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.read",
        "GET /api/me/suggestions",
        false,
        false,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    handle_suggestions_list(state, session.user, None, query).await
}

// ─────────────────────────────────────────────────────────────────────────────
// 3. suggestion_get (GET /api/suggestions/{id})
// ─────────────────────────────────────────────────────────────────────────────

/// Fetches proposal diff, staleness, and block reference titles (`GET /api/suggestions/{id}`).
pub async fn suggestion_get(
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
        "GET /api/suggestions/{id}",
        false,
        false,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let Some(sug_uuid) = parse_uuid_str(&id_str) else {
        return json_err(StatusCode::NOT_FOUND, authz::MSG_NOT_FOUND);
    };

    let pool = state.db.pool();
    let Some(s) = (match load_suggestion_row(pool, sug_uuid).await {
        Ok(r) => r,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    }) else {
        return suggestion_fail_response("not_found", StatusCode::NOT_FOUND, None);
    };

    let perms = match load_user_permissions(pool, &session.user.role).await {
        Ok(p) => p,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let Some(page) = (match community_page_row(pool, s.page_public_id, &session.user).await {
        Ok(p) => p,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    }) else {
        return suggestion_fail_response("not_found", StatusCode::NOT_FOUND, None);
    };

    let auth_u = AuthUser::from(&session.user);
    let auth_page = to_authz_page(&page);
    let sug_auth = SuggestionRow {
        id: s.id,
        author_id: s.author_id,
    };
    if !authz::decide_page_read(&auth_u, &auth_page, &perms).0
        || !authz::decide_suggestion_view(&auth_u, &auth_page, &sug_auth, &perms).0
    {
        return suggestion_fail_response("not_found", StatusCode::NOT_FOUND, None);
    }

    let empty_doc = json!({ "schema": 1, "blocks": [] });
    let cur_doc = page.doc.as_ref().unwrap_or(&empty_doc);
    let blocks = suggestion_blocks(cur_doc);
    let base_map = s.base_blocks.as_object().cloned().unwrap_or_default();
    let ops_arr = s.ops.as_array().cloned().unwrap_or_default();

    let stale = suggestion_stale(cur_doc, &base_map);
    let mut compare = Vec::with_capacity(ops_arr.len());
    let mut render = Vec::new();
    for op in &ops_arr {
        let kind = op.get("op").and_then(Value::as_str).unwrap_or("");
        let bid = op.get("block_id").and_then(Value::as_str);
        let before = if kind == "insert_after" {
            None
        } else {
            bid.and_then(|id| blocks.get(id).or_else(|| base_map.get(id)).cloned())
        };
        let after = if kind == "delete" {
            None
        } else {
            op.get("block").cloned()
        };
        compare.push(json!({
            "op": kind,
            "before": before,
            "after": after,
        }));
        if let Some(b) = before {
            render.push(b);
        }
        if let Some(a) = after {
            render.push(a);
        }
    }

    let extract = doc::extract(&json!({ "schema": 1, "blocks": render }));

    // file_titles
    let file_uuids: Vec<Uuid> = extract
        .files
        .iter()
        .filter_map(|s| parse_uuid_str(s))
        .take(200)
        .collect();
    let mut file_titles: Map<String, Value> = Map::new();
    if !file_uuids.is_empty() {
        #[derive(sqlx::FromRow)]
        struct FTitleRow {
            public_id: Uuid,
            original_name: String,
            size_bytes: i64,
            mime: String,
            scan_status: String,
            exec_content: bool,
            access_level: String,
            team_id: Option<i64>,
            uploaded_by: i64,
        }
        if let Ok(frows) = sqlx::query_as::<_, FTitleRow>(
            "SELECT public_id, original_name, size_bytes, mime, scan_status, exec_content, \
                    access_level, team_id, uploaded_by \
               FROM files WHERE public_id = ANY($1) AND deleted_at IS NULL",
        )
        .bind(&file_uuids)
        .fetch_all(pool)
        .await
        {
            for f in frows {
                if can_read_item(
                    &session.user.role,
                    session.user.id,
                    session.user.team_id,
                    &perms,
                    &f.access_level,
                    f.team_id,
                    f.uploaded_by,
                ) {
                    let is_img = f.mime.starts_with("image/")
                        && f.scan_status == "clean"
                        && !f.exec_content;
                    file_titles.insert(
                        f.public_id.to_string(),
                        json!({
                            "name": f.original_name,
                            "size": f.size_bytes,
                            "image": is_img,
                        }),
                    );
                }
            }
        }
    }

    // link_titles
    let mut link_uuids: Vec<Uuid> = Vec::new();
    for l in &extract.links {
        if let Some(u) = parse_uuid_str(&l.to_page_id) {
            if !link_uuids.contains(&u) {
                link_uuids.push(u);
            }
        }
    }
    let link_map = community_link_titles(pool, &link_uuids, &session.user)
        .await
        .unwrap_or_default();
    let mut link_titles: Map<String, Value> = Map::new();
    for (u, info) in &link_map {
        link_titles.insert(
            u.to_string(),
            json!({ "title": info.title, "icon": info.icon }),
        );
    }

    // mention_labels
    let mut user_ids: Vec<i64> = Vec::new();
    let mut mention_page_uuids: Vec<Uuid> = Vec::new();
    for m in extract.mentions.iter().take(doc::MENTIONS_MAX) {
        match (m.kind.as_str(), &m.id) {
            ("user", doc::MentionId::User(uid)) if doc::is_mention_user_id(*uid) => {
                if !user_ids.contains(uid) {
                    user_ids.push(*uid);
                }
            }
            ("page", doc::MentionId::Text(pid)) if doc::is_mention_page_id(pid) => {
                if let Some(u) = parse_uuid_str(pid) {
                    if !mention_page_uuids.contains(&u) {
                        mention_page_uuids.push(u);
                    }
                }
            }
            _ => {}
        }
    }
    let mut mention_labels: Map<String, Value> = Map::new();
    if !user_ids.is_empty() && can_community_write(&session.user.role) {
        #[derive(sqlx::FromRow)]
        struct MUser {
            id: i64,
            username: String,
            display_name: Option<String>,
            role: String,
        }
        if let Ok(musers) = sqlx::query_as::<_, MUser>(
            "SELECT id, username, display_name, role FROM public.users WHERE id = ANY($1) AND is_active = true",
        )
        .bind(&user_ids)
        .fetch_all(pool)
        .await
        {
            for mu in musers {
                if can_community_write(&mu.role) {
                    mention_labels.insert(
                        format!("user:{}", mu.id),
                        json!({ "label": person_label(mu.display_name.as_deref(), &mu.username) }),
                    );
                }
            }
        }
    }
    let mp_map = community_link_titles(pool, &mention_page_uuids, &session.user)
        .await
        .unwrap_or_default();
    for (u, info) in mp_map {
        mention_labels.insert(
            format!("page:{u}"),
            json!({ "label": info.title, "icon": info.icon }),
        );
    }

    // child_titles
    let mut child_titles: Map<String, Value> = Map::new();
    for cid_str in extract.child_pages.iter().take(200) {
        if let Some(cid) = parse_uuid_str(cid_str) {
            if let Ok(Some(ch)) = community_page_row_nodoc(pool, cid, &session.user).await {
                let ch_auth = to_authz_page(&ch);
                if ch.space_id == page.space_id
                    && authz::decide_page_read(&auth_u, &ch_auth, &perms).0
                {
                    child_titles.insert(
                        cid_str.clone(),
                        json!({ "title": ch.title, "icon": ch.icon }),
                    );
                }
            }
        }
    }

    let summary = build_suggestion_summary(pool, &s, Some(&page), &session.user, &perms).await;
    let can_decide = authz::decide_suggestion_decide(&auth_u, &auth_page, &perms).0;

    (
        StatusCode::OK,
        Json(json!({
            "suggestion": summary,
            "doc_version": page.doc_version,
            "stale": stale,
            "comparison": compare,
            "can_accept": s.status == "open" && !stale && can_decide,
            "can_reject": s.status == "open" && can_decide,
            "file_titles": Value::Object(file_titles),
            "link_titles": Value::Object(link_titles),
            "mention_labels": Value::Object(mention_labels),
            "child_titles": Value::Object(child_titles),
        })),
    )
        .into_response()
}

// ─────────────────────────────────────────────────────────────────────────────
// 4-6. suggestion_accept, suggestion_reject, suggestion_withdraw
// ─────────────────────────────────────────────────────────────────────────────

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AcceptSuggestionBody {
    pub doc_version: i32,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RejectSuggestionBody {
    pub note: Option<String>,
}

fn ensure_empty_json_body(body: Option<Json<Value>>) -> Result<(), Response> {
    match body {
        None => Ok(()),
        Some(Json(Value::Object(map))) if map.is_empty() => Ok(()),
        Some(Json(Value::Array(arr))) if arr.is_empty() => Ok(()),
        _ => Err(suggestion_fail_response(
            "invalid_request",
            StatusCode::BAD_REQUEST,
            None,
        )),
    }
}

async fn lock_suggestion_in_tx(
    tx: &mut Transaction<'_, Postgres>,
    sug_uuid: Uuid,
    viewer: &UserRow,
    perms: &[PermissionSpec],
) -> Result<(PageRow, FullSuggestionRow), Response> {
    let s = match load_suggestion_row(&mut **tx, sug_uuid).await {
        Ok(Some(r)) => r,
        Ok(None) => {
            return Err(suggestion_fail_response(
                "not_found",
                StatusCode::NOT_FOUND,
                None,
            ))
        }
        Err(_) => return Err(json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류")),
    };
    let page = load_suggestion_page_in_tx(tx, s.page_public_id, viewer, perms, true).await?;
    if sqlx::query("SELECT id FROM community.page_suggestions WHERE id = $1 FOR UPDATE")
        .bind(s.id)
        .execute(&mut **tx)
        .await
        .is_err()
    {
        return Err(json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"));
    }
    let s_fresh = match load_suggestion_row(&mut **tx, sug_uuid).await {
        Ok(Some(r)) => r,
        Ok(None) => {
            return Err(suggestion_fail_response(
                "not_found",
                StatusCode::NOT_FOUND,
                None,
            ))
        }
        Err(_) => return Err(json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류")),
    };
    Ok((page, s_fresh))
}

/// Accepts an open proposal and saves a forced version snapshot (`POST /api/suggestions/{id}/accept`).
pub async fn suggestion_accept(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(id_str): AxumPath<String>,
    Json(body): Json<AcceptSuggestionBody>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.write",
        "POST /api/suggestions/{id}/accept",
        false,
        true,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let Some(sug_uuid) = parse_uuid_str(&id_str) else {
        return json_err(StatusCode::NOT_FOUND, authz::MSG_NOT_FOUND);
    };

    let pool = state.db.pool();
    let perms = match load_user_permissions(pool, &session.user.role).await {
        Ok(p) => p,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let mut tx = match pool.begin().await {
        Ok(t) => t,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let (page, s) = match lock_suggestion_in_tx(&mut tx, sug_uuid, &session.user, &perms).await {
        Ok(pair) => pair,
        Err(resp) => {
            let _ = tx.rollback().await;
            return resp;
        }
    };

    let auth_u = AuthUser::from(&session.user);
    let auth_page = to_authz_page(&page);
    if !authz::decide_suggestion_decide(&auth_u, &auth_page, &perms).0 {
        let _ = tx.rollback().await;
        return suggestion_fail_response("forbidden", StatusCode::FORBIDDEN, None);
    }
    if s.status != "open" {
        let _ = tx.rollback().await;
        return suggestion_fail_response("already_decided", StatusCode::BAD_REQUEST, None);
    }
    if body.doc_version != page.doc_version {
        let _ = tx.rollback().await;
        return suggestion_fail_response(
            "version_conflict",
            StatusCode::CONFLICT,
            Some(json!({ "current_version": page.doc_version })),
        );
    }

    let empty_doc = json!({ "schema": 1, "blocks": [] });
    let cur_doc = page.doc.as_ref().unwrap_or(&empty_doc);
    let base_map = s.base_blocks.as_object().cloned().unwrap_or_default();
    let ops_arr = s.ops.as_array().cloned().unwrap_or_default();

    let (decision, saved_opt) = if suggestion_stale(cur_doc, &base_map) {
        ("stale", None)
    } else {
        let Ok(result) = suggestion_apply(cur_doc, &ops_arr) else {
            let _ = tx.rollback().await;
            return suggestion_fail_response("invalid_ops", StatusCode::BAD_REQUEST, None);
        };
        let saved = match community_save_doc_in_tx(
            pool,
            &mut tx,
            page.id,
            &session.user,
            SaveDocInput {
                title: None,
                doc: Some(result),
                doc_version: body.doc_version,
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
        ("accepted", Some(saved))
    };

    let applied_version = saved_opt.as_ref().map(|r| r.doc_version);
    // Only updates the 5 columns granted to `tbox_app` on `community.page_suggestions`.
    if sqlx::query(
        "UPDATE community.page_suggestions \
            SET status = $1, decided_by = $2, decided_at = now(), \
                decision_note = NULL, applied_version = $3 \
          WHERE id = $4 AND status = 'open'",
    )
    .bind(decision)
    .bind(session.user.id)
    .bind(applied_version)
    .bind(s.id)
    .execute(&mut *tx)
    .await
    .is_err()
    {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    if tx.commit().await.is_err() {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    let action = if decision == "accepted" {
        "suggestion.accept"
    } else {
        "suggestion.stale"
    };
    let page_title = target_title(&page.title);
    let mut det = Map::new();
    det.insert("suggestion_id".to_string(), json!(sug_uuid.to_string()));
    if let Some(v) = applied_version {
        det.insert("version".to_string(), json!(v));
    }
    let det_val = Value::Object(det);
    audit_community(
        &state,
        &ctx,
        Some(&session.user),
        action,
        Some("page"),
        Some(page.id),
        Some(&page_title),
        "allow",
        None,
        Some(&det_val),
        if decision == "accepted" {
            "편집 제안 수락"
        } else {
            "편집 제안 충돌 만료"
        },
    )
    .await;

    let notif_kind = if decision == "accepted" {
        "suggestion_accepted"
    } else {
        "suggestion_stale"
    };
    notify_suggestion(pool, s.author_id, notif_kind, page.public_id, session.user.id).await;

    if decision == "stale" {
        return suggestion_fail_response("suggestion_stale", StatusCode::CONFLICT, None);
    }

    let mut out = Map::new();
    out.insert("id".to_string(), json!(sug_uuid.to_string()));
    out.insert("status".to_string(), json!(decision));
    if let Some(sv) = saved_opt {
        out.insert("doc_version".to_string(), json!(sv.doc_version));
        out.insert("title".to_string(), json!(sv.title));
        out.insert("block_count".to_string(), json!(sv.block_count));
    }

    (StatusCode::OK, Json(Value::Object(out))).into_response()
}

/// Rejects an open proposal (`POST /api/suggestions/{id}/reject`).
pub async fn suggestion_reject(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(id_str): AxumPath<String>,
    body: Option<Json<RejectSuggestionBody>>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.write",
        "POST /api/suggestions/{id}/reject",
        false,
        true,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let Some(sug_uuid) = parse_uuid_str(&id_str) else {
        return json_err(StatusCode::NOT_FOUND, authz::MSG_NOT_FOUND);
    };
    let note = match clean_suggestion_note(body.as_ref().and_then(|b| b.note.as_deref())) {
        Ok(n) => n,
        Err(resp) => return resp,
    };

    let pool = state.db.pool();
    let perms = match load_user_permissions(pool, &session.user.role).await {
        Ok(p) => p,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let mut tx = match pool.begin().await {
        Ok(t) => t,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let (page, s) = match lock_suggestion_in_tx(&mut tx, sug_uuid, &session.user, &perms).await {
        Ok(pair) => pair,
        Err(resp) => {
            let _ = tx.rollback().await;
            return resp;
        }
    };

    let auth_u = AuthUser::from(&session.user);
    let auth_page = to_authz_page(&page);
    if !authz::decide_suggestion_decide(&auth_u, &auth_page, &perms).0 {
        let _ = tx.rollback().await;
        return suggestion_fail_response("forbidden", StatusCode::FORBIDDEN, None);
    }
    if s.status != "open" {
        let _ = tx.rollback().await;
        return suggestion_fail_response("already_decided", StatusCode::BAD_REQUEST, None);
    }

    if sqlx::query(
        "UPDATE community.page_suggestions \
            SET status = 'rejected', decided_by = $1, decided_at = now(), \
                decision_note = $2, applied_version = NULL \
          WHERE id = $3 AND status = 'open'",
    )
    .bind(session.user.id)
    .bind(&note)
    .bind(s.id)
    .execute(&mut *tx)
    .await
    .is_err()
    {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    if tx.commit().await.is_err() {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    let page_title = target_title(&page.title);
    let det = json!({ "suggestion_id": sug_uuid.to_string() });
    audit_community(
        &state,
        &ctx,
        Some(&session.user),
        "suggestion.reject",
        Some("page"),
        Some(page.id),
        Some(&page_title),
        "allow",
        None,
        Some(&det),
        "편집 제안 반려",
    )
    .await;

    notify_suggestion(
        pool,
        s.author_id,
        "suggestion_rejected",
        page.public_id,
        session.user.id,
    )
    .await;

    (
        StatusCode::OK,
        Json(json!({ "id": sug_uuid.to_string(), "status": "rejected" })),
    )
        .into_response()
}

/// Withdraws the caller's own open proposal (`POST /api/suggestions/{id}/withdraw`).
pub async fn suggestion_withdraw(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(id_str): AxumPath<String>,
    body: Option<Json<Value>>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.write",
        "POST /api/suggestions/{id}/withdraw",
        false,
        true,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    if let Err(resp) = ensure_empty_json_body(body) {
        return resp;
    }

    let Some(sug_uuid) = parse_uuid_str(&id_str) else {
        return json_err(StatusCode::NOT_FOUND, authz::MSG_NOT_FOUND);
    };

    let pool = state.db.pool();
    let perms = match load_user_permissions(pool, &session.user.role).await {
        Ok(p) => p,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let mut tx = match pool.begin().await {
        Ok(t) => t,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let (page, s) = match lock_suggestion_in_tx(&mut tx, sug_uuid, &session.user, &perms).await {
        Ok(pair) => pair,
        Err(resp) => {
            let _ = tx.rollback().await;
            return resp;
        }
    };

    if s.author_id != session.user.id {
        let _ = tx.rollback().await;
        return suggestion_fail_response("not_found", StatusCode::NOT_FOUND, None);
    }
    if s.status != "open" {
        let _ = tx.rollback().await;
        return suggestion_fail_response("already_decided", StatusCode::BAD_REQUEST, None);
    }

    if sqlx::query(
        "UPDATE community.page_suggestions \
            SET status = 'withdrawn', decided_by = $1, decided_at = now(), \
                decision_note = NULL, applied_version = NULL \
          WHERE id = $2 AND status = 'open'",
    )
    .bind(session.user.id)
    .bind(s.id)
    .execute(&mut *tx)
    .await
    .is_err()
    {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    if tx.commit().await.is_err() {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    let page_title = target_title(&page.title);
    let det = json!({ "suggestion_id": sug_uuid.to_string() });
    audit_community(
        &state,
        &ctx,
        Some(&session.user),
        "suggestion.withdraw",
        Some("page"),
        Some(page.id),
        Some(&page_title),
        "allow",
        None,
        Some(&det),
        "편집 제안 철회",
    )
    .await;

    (
        StatusCode::OK,
        Json(json!({ "id": sug_uuid.to_string(), "status": "withdrawn" })),
    )
        .into_response()
}

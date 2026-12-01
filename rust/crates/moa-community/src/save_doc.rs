use std::collections::HashSet;

use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::{json, Value};
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use moa_core::authz::PermissionSpec;
use moa_core::search_text::index_text;
use moa_db::models::UserRow;

use crate::context::json_err;
use crate::shared_sql::{
    community_attachment_refs_ok, community_attachments_sensitive, community_authz,
    community_buttons_ok, community_check_changes, community_embed_hosts_allowed,
    community_file_refs_ok, community_file_refs_private_readable, community_insert_check_events,
    community_insert_snapshot, community_last_snapshot, community_page_row_by_id,
    community_page_tags, community_palette_names, community_rewrite_derived, community_space_row,
    community_squash_snapshot, doc, load_user_permissions, PageRow, SpaceRow,
};

/// Input payload for `community_save_doc`.
#[derive(Debug, Clone)]
pub struct SaveDocInput {
    pub title: Option<String>,
    pub doc: Option<Value>,
    pub doc_version: i32,
}

/// Optional flags controlling snapshot behavior and allowed fields.
#[derive(Debug, Clone)]
pub struct SaveDocOptions {
    pub force_snapshot: bool,
    pub summary: Option<String>,
}

impl Default for SaveDocOptions {
    fn default() -> Self {
        Self {
            force_snapshot: false,
            summary: None,
        }
    }
}

/// Result returned from a successful document save.
#[derive(Debug, Clone, Serialize)]
pub struct SaveDocResult {
    pub id: i64,
    pub public_id: Uuid,
    pub title: String,
    pub doc_version: i32,
    pub block_count: i32,
    pub plain_text: String,
    pub updated_at: DateTime<Utc>,
    pub squashed: bool,
    pub granted_by: &'static str,
}

/// Error returned by `community_save_doc`.
#[derive(Debug)]
pub enum SaveDocError {
    Http {
        status: StatusCode,
        code: &'static str,
        message: String,
        extra: Option<Value>,
    },
    Db(sqlx::Error),
}

impl From<sqlx::Error> for SaveDocError {
    fn from(e: sqlx::Error) -> Self {
        Self::Db(e)
    }
}

impl SaveDocError {
    fn http(status: StatusCode, code: &'static str, message: impl Into<String>) -> Self {
        Self::Http {
            status,
            code,
            message: message.into(),
            extra: None,
        }
    }

    pub fn into_response(self) -> Response {
        match self {
            SaveDocError::Http {
                status,
                code,
                message,
                extra,
            } => {
                if let Some(mut obj) = extra.and_then(|v| v.as_object().cloned()) {
                    obj.insert("error".to_string(), json!(code));
                    obj.insert("message".to_string(), json!(message));
                    (status, axum::Json(Value::Object(obj))).into_response()
                } else {
                    json_err(status, &message)
                }
            }
            SaveDocError::Db(_) => json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
        }
    }
}

/// Saves a community page document within an active PostgreSQL transaction,
/// enforcing row lock, optimistic concurrency (`doc_version`), file/attachment/embed/button/palette checks,
/// 5-minute snapshot squashing, derived block/link rewrites, checklist history, and post-save hooks.
pub async fn community_save_doc_in_tx(
    pool: &PgPool,
    tx: &mut Transaction<'_, Postgres>,
    page_id: i64,
    actor: &UserRow,
    input: SaveDocInput,
    opts: SaveDocOptions,
) -> Result<SaveDocResult, SaveDocError> {
    if input.doc_version < 1 {
        return Err(SaveDocError::http(
            StatusCode::BAD_REQUEST,
            "invalid_doc_version",
            "문서 버전 값이 올바르지 않습니다.",
        ));
    }

    let row = community_page_row_by_id(&mut **tx, page_id, actor, true, false, true)
        .await?
        .ok_or_else(|| SaveDocError::http(StatusCode::NOT_FOUND, "not_found", "페이지를 찾을 수 없습니다."))?;

    let (can_read, _) = community_authz::decide_page_read(actor, &row);
    if !can_read {
        return Err(SaveDocError::http(
            StatusCode::NOT_FOUND,
            "not_found",
            "페이지를 찾을 수 없습니다.",
        ));
    }
    let (can_change, change_code) = community_authz::decide_page_change(actor, &row);
    if !can_change {
        return Err(SaveDocError::http(
            StatusCode::FORBIDDEN,
            change_code,
            "이 문서를 수정할 권한이 없습니다.",
        ));
    }

    if input.doc_version != row.doc_version {
        return Err(SaveDocError::Http {
            status: StatusCode::CONFLICT,
            code: "conflict",
            message: "다른 곳에서 먼저 저장되었습니다.".to_string(),
            extra: Some(json!({
                "doc_version": row.doc_version,
                "updated_at": row.updated_at,
            })),
        });
    }

    let next_title = match input.title {
        Some(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                doc::DEFAULT_TITLE.to_string()
            } else if trimmed.chars().count() > doc::MAX_TITLE_CHARS {
                return Err(SaveDocError::http(
                    StatusCode::BAD_REQUEST,
                    "title_too_long",
                    "제목이 너무 깁니다(최대 200자).",
                ));
            } else {
                trimmed.to_string()
            }
        }
        None => row.title.clone(),
    };

    let empty_doc = doc::empty_doc();
    let old_doc = row.doc.as_ref().unwrap_or(&empty_doc);
    let next_doc = match input.doc {
        Some(d) => {
            if let Err(code) = doc::validate_doc(&d) {
                return Err(SaveDocError::http(
                    StatusCode::BAD_REQUEST,
                    code,
                    "문서 본문 형식이 올바르지 않습니다.",
                ));
            }
            d
        }
        None => old_doc.clone(),
    };

    let old_extract = doc::extract_doc(old_doc);
    let new_extract = doc::extract_doc(&next_doc);
    let perms = load_user_permissions(pool, &actor.role).await?;

    validate_doc_references(pool, actor, &perms, &row, &old_extract, &new_extract).await?;

    // Check snapshot squashing rule (5 minutes, same editor, no summary, no accepted suggestion at current version)
    let last_snap = community_last_snapshot(&mut **tx, row.id).await?;
    let has_accepted_suggestion: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM community.page_suggestions \
         WHERE page_id = $1 AND status = 'accepted' AND applied_version = $2)",
    )
    .bind(row.id)
    .bind(row.doc_version)
    .fetch_one(&mut **tx)
    .await?;

    let squashed = !opts.force_snapshot
        && !has_accepted_suggestion
        && community_squash_snapshot(last_snap.as_ref(), actor.id, opts.summary.as_deref());

    if !squashed {
        community_insert_snapshot(
            tx,
            row.id,
            row.doc_version,
            &row.title,
            old_doc,
            row.last_edited_by.unwrap_or(actor.id),
            opts.summary.as_deref(),
        )
        .await?;
    }

    let tags = community_page_tags(pool, row.id).await?;
    let tags_joined = tags.join(" ");
    let (tsv_input, _) = index_text(&[
        &next_title,
        &new_extract.plain_text,
        &tags_joined,
    ]);

    let new_version = row.doc_version + 1;
    let block_count = new_extract.block_count as i32;

    let updated_at: Option<DateTime<Utc>> = sqlx::query_scalar(
        "UPDATE community.pages \
            SET title = $1, \
                doc = $2, \
                doc_version = $3, \
                plain_text = $4, \
                search_tsv = to_tsvector('simple', $5), \
                block_count = $6, \
                last_edited_by = $7, \
                updated_at = now() \
          WHERE id = $8 \
            AND deleted_at IS NULL \
            AND doc_version = $9 \
            AND visibility = $10 \
            AND COALESCE(published_board_id, 0) = COALESCE($11, 0) \
         RETURNING updated_at",
    )
    .bind(&next_title)
    .bind(&next_doc)
    .bind(new_version)
    .bind(&new_extract.plain_text)
    .bind(&tsv_input)
    .bind(block_count)
    .bind(actor.id)
    .bind(row.id)
    .bind(row.doc_version)
    .bind(&row.visibility)
    .bind(row.published_board_id)
    .fetch_optional(&mut **tx)
    .await?;

    let Some(updated_at) = updated_at else {
        return Err(SaveDocError::http(
            StatusCode::CONFLICT,
            "conflict",
            "다른 곳에서 먼저 저장되었습니다.",
        ));
    };

    community_rewrite_derived(
        tx,
        row.id,
        &new_extract.block_rows,
        &new_extract.link_refs,
    )
    .await?;

    let check_changes =
        community_check_changes(&old_extract.todo_states, &new_extract.todo_states);
    if !check_changes.is_empty() {
        community_insert_check_events(tx, row.id, actor.id, &check_changes).await?;
    }

    community_after_doc_save(tx, actor, &row, &new_extract, new_version).await?;

    Ok(SaveDocResult {
        id: row.id,
        public_id: row.public_id,
        title: next_title,
        doc_version: new_version,
        block_count,
        plain_text: new_extract.plain_text,
        updated_at,
        squashed,
        granted_by: change_code,
    })
}

/// Convenience wrapper that starts and commits its own transaction around `community_save_doc_in_tx`.
pub async fn community_save_doc(
    pool: &PgPool,
    page_id: i64,
    actor: &UserRow,
    input: SaveDocInput,
    opts: SaveDocOptions,
) -> Result<SaveDocResult, SaveDocError> {
    let mut tx = pool.begin().await?;
    let res = community_save_doc_in_tx(pool, &mut tx, page_id, actor, input, opts).await?;
    tx.commit().await?;
    Ok(res)
}

async fn validate_doc_references(
    pool: &PgPool,
    actor: &UserRow,
    perms: &[PermissionSpec],
    row: &PageRow,
    old_extract: &doc::DocExtract,
    new_extract: &doc::DocExtract,
) -> Result<(), SaveDocError> {
    // 1. Newly added tbox:<uuid> file references
    let old_files: HashSet<Uuid> = old_extract.tbox_file_refs.iter().copied().collect();
    let added_files: Vec<Uuid> = new_extract
        .tbox_file_refs
        .iter()
        .copied()
        .filter(|id| !old_files.contains(id))
        .collect();
    if !added_files.is_empty() {
        let board_row: Option<SpaceRow> = if row.space_kind == "board" {
            community_space_row(pool, row.space_id).await?
        } else if row.visibility == "published" {
            if let Some(bid) = row.published_board_id {
                community_space_row(pool, bid).await?
            } else {
                None
            }
        } else {
            None
        };

        let target_vis = if row.space_kind == "team" {
            "team"
        } else {
            community_authz::base_visibility(row).unwrap_or("private")
        };
        let owner_tid = if row.space_kind == "team" {
            row.space_team_id
        } else {
            row.owner_team_id
        };

        if row.space_kind == "personal" && target_vis == "private" && board_row.is_none() {
            let (ok, _) =
                community_file_refs_private_readable(pool, &added_files, actor, perms).await?;
            if !ok {
                return Err(SaveDocError::http(
                    StatusCode::FORBIDDEN,
                    "file_not_readable",
                    "읽을 수 없는 자료실 파일이 포함되어 있습니다.",
                ));
            }
        } else {
            let (ok, bad) = community_file_refs_ok(
                pool,
                &added_files,
                target_vis,
                owner_tid,
                board_row.as_ref(),
            )
            .await?;
            if !ok {
                let bad_strs: Vec<String> = bad.into_iter().map(|u| u.to_string()).collect();
                return Err(SaveDocError::Http {
                    status: StatusCode::BAD_REQUEST,
                    code: "file_too_narrow",
                    message: "문서 공개 범위보다 좁은 등급의 파일이 포함되어 있습니다."
                        .to_string(),
                    extra: Some(json!({ "file_ids": bad_strs })),
                });
            }
        }
    }

    // 2. Newly added att:<uuid> page attachment references
    let old_atts: HashSet<Uuid> = old_extract.attachment_refs.iter().copied().collect();
    let added_atts: Vec<Uuid> = new_extract
        .attachment_refs
        .iter()
        .copied()
        .filter(|id| !old_atts.contains(id))
        .collect();
    if !added_atts.is_empty() {
        if !community_attachment_refs_ok(pool, &added_atts, row.id).await? {
            return Err(SaveDocError::http(
                StatusCode::BAD_REQUEST,
                "invalid_attachment",
                "이 문서에 속하지 않은 첨부 파일이 있습니다.",
            ));
        }
        let is_private_personal = row.space_kind == "personal" && row.visibility == "private";
        if !is_private_personal && community_attachments_sensitive(pool, row.id).await? {
            return Err(SaveDocError::http(
                StatusCode::BAD_REQUEST,
                "sensitive_attachment",
                "민감정보가 포함된 첨부 파일은 비공개 개인 문서에만 둘 수 있습니다.",
            ));
        }
    }

    // 3. Newly added automation buttons
    let old_btns: HashSet<Uuid> = old_extract.button_ids.iter().copied().collect();
    let added_btns: Vec<Uuid> = new_extract
        .button_ids
        .iter()
        .copied()
        .filter(|id| !old_btns.contains(id))
        .collect();
    if !added_btns.is_empty() && !community_buttons_ok(pool, &added_btns, row.id).await? {
        return Err(SaveDocError::http(
            StatusCode::BAD_REQUEST,
            "invalid_button",
            "유효하지 않은 자동 작업 버튼이 포함되어 있습니다.",
        ));
    }

    // 4. Newly added embed hosts
    let old_hosts: HashSet<&str> = old_extract.embed_hosts.iter().map(String::as_str).collect();
    let added_hosts: Vec<&str> = new_extract
        .embed_hosts
        .iter()
        .map(String::as_str)
        .filter(|h| !old_hosts.contains(h))
        .collect();
    if !added_hosts.is_empty() {
        let allowed: HashSet<String> = community_embed_hosts_allowed(pool)
            .await?
            .into_iter()
            .collect();
        if added_hosts.iter().any(|h| !allowed.contains(*h)) {
            return Err(SaveDocError::http(
                StatusCode::BAD_REQUEST,
                "embed_host_not_allowed",
                "허용되지 않은 임베드 주소가 포함되어 있습니다.",
            ));
        }
    }

    // 5. Newly added custom palette color names
    let old_palettes: HashSet<&str> = old_extract.palette_names.iter().map(String::as_str).collect();
    let added_palettes: Vec<&str> = new_extract
        .palette_names
        .iter()
        .map(String::as_str)
        .filter(|p| !old_palettes.contains(p))
        .collect();
    if !added_palettes.is_empty() {
        let valid: HashSet<String> = community_palette_names(pool).await?.into_iter().collect();
        if added_palettes.iter().any(|p| !valid.contains(*p)) {
            return Err(SaveDocError::http(
                StatusCode::BAD_REQUEST,
                "invalid_palette_color",
                "등록되지 않은 팔레트 색상이 포함되어 있습니다.",
            ));
        }
    }

    Ok(())
}

/// Runs post-save synchronization inside the same transaction:
/// - updates `community.synced_sources` & `community.synced_references`
/// - revokes stale AI permissions/embeddings and marks `community.embedding_queue` blocked for `new_version`
pub async fn community_after_doc_save(
    tx: &mut Transaction<'_, Postgres>,
    actor: &UserRow,
    row: &PageRow,
    extract: &doc::DocExtract,
    new_version: i32,
) -> Result<(), sqlx::Error> {
    // Synced sources & references
    let source_ids: Vec<Uuid> = extract.synced_sources.iter().map(|(id, _)| *id).collect();
    if source_ids.is_empty() {
        sqlx::query(
            "UPDATE community.synced_sources \
                SET deleted_at = now() \
              WHERE page_id = $1 AND deleted_at IS NULL",
        )
        .bind(row.id)
        .execute(&mut **tx)
        .await?;
    } else {
        sqlx::query(
            "UPDATE community.synced_sources \
                SET deleted_at = now() \
              WHERE page_id = $1 AND deleted_at IS NULL AND NOT (public_id = ANY($2))",
        )
        .bind(row.id)
        .bind(&source_ids)
        .execute(&mut **tx)
        .await?;
    }

    for (sid, blocks) in &extract.synced_sources {
        sqlx::query(
            "INSERT INTO community.synced_sources (public_id, page_id, blocks, version, updated_by, updated_at, deleted_at) \
             VALUES ($1, $2, $3, 1, $4, now(), NULL) \
             ON CONFLICT (public_id) DO UPDATE \
                SET blocks = EXCLUDED.blocks, \
                    version = community.synced_sources.version + 1, \
                    updated_by = EXCLUDED.updated_by, \
                    updated_at = now(), \
                    deleted_at = NULL \
              WHERE community.synced_sources.page_id = EXCLUDED.page_id",
        )
        .bind(sid)
        .bind(row.id)
        .bind(blocks)
        .bind(actor.id)
        .execute(&mut **tx)
        .await?;
    }

    sqlx::query("DELETE FROM community.synced_references WHERE page_id = $1")
        .bind(row.id)
        .execute(&mut **tx)
        .await?;
    for sid in &extract.synced_references {
        sqlx::query(
            "INSERT INTO community.synced_references (page_id, source_id) \
             VALUES ($1, $2) ON CONFLICT DO NOTHING",
        )
        .bind(row.id)
        .bind(sid)
        .execute(&mut **tx)
        .await?;
    }

    // AI embedding invalidation / blocked re-consent queue (matches community_embedding_after_save)
    sqlx::query("DELETE FROM community.ai_page_permissions WHERE page_id = $1")
        .bind(row.id)
        .execute(&mut **tx)
        .await?;
    sqlx::query("DELETE FROM community.page_embeddings WHERE page_id = $1")
        .bind(row.id)
        .execute(&mut **tx)
        .await?;
    sqlx::query(
        "INSERT INTO community.embedding_queue (page_id, version, state) \
         VALUES ($1, $2, 'blocked') \
         ON CONFLICT (page_id) DO UPDATE \
            SET version = EXCLUDED.version, \
                next_chunk = 0, \
                total_chunks = 0, \
                state = 'blocked', \
                updated_at = now()",
    )
    .bind(row.id)
    .bind(new_version)
    .execute(&mut **tx)
    .await?;

    Ok(())
}

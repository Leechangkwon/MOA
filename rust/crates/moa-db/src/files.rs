use chrono::{DateTime, Utc};
use moa_core::authz::{can_edit_or_delete_item, can_read_item, PermissionSpec};
use serde_json::json;
use uuid::Uuid;

use crate::models::{FileListItem, FolderRow, ShareDownloadInfo, ShareLinkRow, TeamRow};
use crate::Database;

#[derive(Debug)]
pub struct InsertFileInput<'a> {
    pub public_id: Uuid,
    pub original_name: &'a str,
    pub stored_name: &'a str,
    pub ext: &'a str,
    pub mime: &'a str,
    pub size_bytes: i64,
    pub sha256: &'a str,
    pub description: &'a str,
    pub access_level: &'a str,
    pub team_id: Option<i64>,
    pub uploaded_by: i64,
    pub folder_id: Option<i64>,
}

#[derive(Debug)]
pub enum ShareConsumeOutcome {
    Allowed(Box<ShareDownloadInfo>),
    Denied {
        reason: &'static str,
        target_type: &'static str,
        target_id: Option<i64>,
        target_name: Option<String>,
        access_level: Option<String>,
        detail: serde_json::Value,
    },
}

#[derive(Debug, sqlx::FromRow)]
struct LockedShareRow {
    share_id: i64,
    created_by: i64,
    max_downloads: i32,
    download_count: i32,
    revoked_at: Option<DateTime<Utc>>,
    is_expired: bool,
    issued_by: String,
    issuer_role: String,
    issuer_team_id: Option<i64>,
    issuer_active: bool,
    issuer_expired: bool,
    file_id: i64,
    original_name: String,
    stored_name: String,
    mime: String,
    size_bytes: i64,
    access_level: String,
    file_team_id: Option<i64>,
    uploaded_by: i64,
    sha256: String,
    scan_status: String,
    exec_content: bool,
    deleted_at: Option<DateTime<Utc>>,
    purged_at: Option<DateTime<Utc>>,
}

pub fn escape_ilike(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '\\' | '%' | '_' => {
                out.push('\\');
                out.push(ch);
            }
            _ => out.push(ch),
        }
    }
    out
}

impl Database {
    pub async fn list_active_teams(&self) -> Result<Vec<TeamRow>, sqlx::Error> {
        sqlx::query_as::<_, TeamRow>(
            "SELECT id, name, is_active FROM teams WHERE is_active = true ORDER BY name ASC",
        )
        .fetch_all(&self.pool)
        .await
    }

    pub async fn team_exists_active(&self, team_id: i64) -> Result<bool, sqlx::Error> {
        sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT 1 FROM teams WHERE id = $1 AND is_active = true)",
        )
        .bind(team_id)
        .fetch_one(&self.pool)
        .await
    }

    pub async fn list_folders(&self) -> Result<Vec<FolderRow>, sqlx::Error> {
        sqlx::query_as::<_, FolderRow>(
            "SELECT fo.id, fo.parent_id, fo.name, fo.depth, fo.access_level, fo.team_id, \
                    t.name AS team_name, fo.created_by, fo.created_at, fo.updated_at \
             FROM folders fo \
             LEFT JOIN teams t ON t.id = fo.team_id \
             ORDER BY fo.depth ASC, fo.name ASC",
        )
        .fetch_all(&self.pool)
        .await
    }

    pub async fn find_folder(&self, folder_id: i64) -> Result<Option<FolderRow>, sqlx::Error> {
        sqlx::query_as::<_, FolderRow>(
            "SELECT fo.id, fo.parent_id, fo.name, fo.depth, fo.access_level, fo.team_id, \
                    t.name AS team_name, fo.created_by, fo.created_at, fo.updated_at \
             FROM folders fo \
             LEFT JOIN teams t ON t.id = fo.team_id \
             WHERE fo.id = $1",
        )
        .bind(folder_id)
        .fetch_optional(&self.pool)
        .await
    }

    pub async fn create_folder(
        &self,
        parent_id: Option<i64>,
        name: &str,
        depth: i32,
        access_level: &str,
        team_id: Option<i64>,
        created_by: i64,
    ) -> Result<i64, sqlx::Error> {
        sqlx::query_scalar(
            "INSERT INTO folders (parent_id, name, depth, access_level, team_id, created_by) \
             VALUES ($1, $2, $3, $4, $5, $6) RETURNING id",
        )
        .bind(parent_id)
        .bind(name)
        .bind(depth)
        .bind(access_level)
        .bind(team_id)
        .bind(created_by)
        .fetch_one(&self.pool)
        .await
    }

    pub async fn update_folder(
        &self,
        folder_id: i64,
        name: &str,
        access_level: &str,
        team_id: Option<i64>,
    ) -> Result<(), sqlx::Error> {
        sqlx::query(
            "UPDATE folders SET name = $2, access_level = $3, team_id = $4, updated_at = now() WHERE id = $1",
        )
        .bind(folder_id)
        .bind(name)
        .bind(access_level)
        .bind(team_id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn folder_has_children_or_files(&self, folder_id: i64) -> Result<bool, sqlx::Error> {
        sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT 1 FROM folders WHERE parent_id = $1) \
                 OR EXISTS(SELECT 1 FROM files WHERE folder_id = $1)",
        )
        .bind(folder_id)
        .fetch_one(&self.pool)
        .await
    }

    pub async fn delete_folder(&self, folder_id: i64) -> Result<bool, sqlx::Error> {
        let res = sqlx::query("DELETE FROM folders WHERE id = $1")
            .bind(folder_id)
            .execute(&self.pool)
            .await?;
        Ok(res.rows_affected() == 1)
    }

    pub async fn user_daily_upload_bytes(&self, user_id: i64) -> Result<i64, sqlx::Error> {
        sqlx::query_scalar::<_, i64>(
            "SELECT COALESCE(SUM(size_bytes), 0)::bigint \
             FROM files \
             WHERE uploaded_by = $1 AND created_at >= date_trunc('day', now())",
        )
        .bind(user_id)
        .fetch_one(&self.pool)
        .await
    }

    pub async fn insert_file(&self, input: &InsertFileInput<'_>) -> Result<i64, sqlx::Error> {
        sqlx::query_scalar(
            "INSERT INTO files (public_id, original_name, stored_name, ext, mime, size_bytes, sha256, \
                                description, access_level, team_id, uploaded_by, scan_status, folder_id) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, 'clean', $12) \
             RETURNING id",
        )
        .bind(input.public_id)
        .bind(input.original_name)
        .bind(input.stored_name)
        .bind(input.ext)
        .bind(input.mime)
        .bind(input.size_bytes)
        .bind(input.sha256)
        .bind(input.description)
        .bind(input.access_level)
        .bind(input.team_id)
        .bind(input.uploaded_by)
        .bind(input.folder_id)
        .fetch_one(&self.pool)
        .await
    }

    pub async fn list_active_files(
        &self,
        folder_filter: Option<Option<i64>>,
        search_q: Option<&str>,
        sort_by: &str,
        sort_dir: &str,
    ) -> Result<Vec<FileListItem>, sqlx::Error> {
        let order_col = match sort_by {
            "name" => "f.original_name",
            "size" => "f.size_bytes",
            _ => "f.created_at",
        };
        let order_dir = if sort_dir == "asc" { "ASC" } else { "DESC" };

        let like_pattern = search_q
            .map(str::trim)
            .filter(|q| !q.is_empty())
            .map(|q| format!("%{}%", escape_ilike(q)));

        let mut sql = String::from(
            "SELECT f.id, f.public_id, f.original_name, f.stored_name, f.ext, f.mime, \
                    f.size_bytes, f.sha256, f.description, f.access_level, f.team_id, \
                    t.name AS team_name, f.uploaded_by, u.username AS uploader_username, \
                    u.display_name AS uploader_display_name, f.scan_status, f.exec_content, \
                    f.created_at, f.deleted_at, f.purged_at, f.folder_id, fo.name AS folder_name \
             FROM files f \
             JOIN users u ON u.id = f.uploaded_by \
             LEFT JOIN teams t ON t.id = f.team_id \
             LEFT JOIN folders fo ON fo.id = f.folder_id \
             WHERE f.deleted_at IS NULL AND f.purged_at IS NULL ",
        );

        let specific_folder = match folder_filter {
            Some(Some(fid)) => Some(fid),
            Some(None) => {
                sql.push_str("AND f.folder_id IS NULL ");
                None
            }
            None => None,
        };

        if like_pattern.is_some() {
            sql.push_str(
                "AND (f.original_name ILIKE $1 ESCAPE '\\' OR f.description ILIKE $1 ESCAPE '\\') ",
            );
            if specific_folder.is_some() {
                sql.push_str("AND f.folder_id = $2 ");
            }
        } else if specific_folder.is_some() {
            sql.push_str("AND f.folder_id = $1 ");
        }

        sql.push_str(&format!("ORDER BY {order_col} {order_dir}, f.id DESC LIMIT 500"));

        let mut q = sqlx::query_as::<_, FileListItem>(&sql);
        if let Some(pat) = like_pattern {
            q = q.bind(pat);
            if let Some(fid) = specific_folder {
                q = q.bind(fid);
            }
        } else if let Some(fid) = specific_folder {
            q = q.bind(fid);
        }

        q.fetch_all(&self.pool).await
    }

    pub async fn list_trash_files(&self) -> Result<Vec<FileListItem>, sqlx::Error> {
        sqlx::query_as::<_, FileListItem>(
            "SELECT f.id, f.public_id, f.original_name, f.stored_name, f.ext, f.mime, \
                    f.size_bytes, f.sha256, f.description, f.access_level, f.team_id, \
                    t.name AS team_name, f.uploaded_by, u.username AS uploader_username, \
                    u.display_name AS uploader_display_name, f.scan_status, f.exec_content, \
                    f.created_at, f.deleted_at, f.purged_at, f.folder_id, fo.name AS folder_name \
             FROM files f \
             JOIN users u ON u.id = f.uploaded_by \
             LEFT JOIN teams t ON t.id = f.team_id \
             LEFT JOIN folders fo ON fo.id = f.folder_id \
             WHERE f.deleted_at IS NOT NULL AND f.purged_at IS NULL \
             ORDER BY f.deleted_at DESC, f.id DESC \
             LIMIT 300",
        )
        .fetch_all(&self.pool)
        .await
    }

    pub async fn find_file_by_public_id(
        &self,
        public_id: Uuid,
        include_deleted: bool,
    ) -> Result<Option<FileListItem>, sqlx::Error> {
        let deleted_clause = if include_deleted {
            ""
        } else {
            "AND f.deleted_at IS NULL"
        };
        let sql = format!(
            "SELECT f.id, f.public_id, f.original_name, f.stored_name, f.ext, f.mime, \
                    f.size_bytes, f.sha256, f.description, f.access_level, f.team_id, \
                    t.name AS team_name, f.uploaded_by, u.username AS uploader_username, \
                    u.display_name AS uploader_display_name, f.scan_status, f.exec_content, \
                    f.created_at, f.deleted_at, f.purged_at, f.folder_id, fo.name AS folder_name \
             FROM files f \
             JOIN users u ON u.id = f.uploaded_by \
             LEFT JOIN teams t ON t.id = f.team_id \
             LEFT JOIN folders fo ON fo.id = f.folder_id \
             WHERE f.public_id = $1 AND f.purged_at IS NULL {deleted_clause}"
        );
        sqlx::query_as::<_, FileListItem>(&sql)
            .bind(public_id)
            .fetch_optional(&self.pool)
            .await
    }

    pub async fn update_file_meta(
        &self,
        file_id: i64,
        original_name: &str,
        description: &str,
        access_level: &str,
        team_id: Option<i64>,
        folder_id: Option<i64>,
    ) -> Result<(), sqlx::Error> {
        sqlx::query(
            "UPDATE files \
             SET original_name = $2, description = $3, access_level = $4, team_id = $5, folder_id = $6 \
             WHERE id = $1 AND deleted_at IS NULL",
        )
        .bind(file_id)
        .bind(original_name)
        .bind(description)
        .bind(access_level)
        .bind(team_id)
        .bind(folder_id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn soft_delete_file(&self, file_id: i64, deleted_by: i64) -> Result<(), sqlx::Error> {
        sqlx::query(
            "UPDATE files SET deleted_at = now(), deleted_by = $2 WHERE id = $1 AND deleted_at IS NULL",
        )
        .bind(file_id)
        .bind(deleted_by)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn restore_file(&self, file_id: i64) -> Result<(), sqlx::Error> {
        sqlx::query(
            "UPDATE files SET deleted_at = NULL, deleted_by = NULL WHERE id = $1 AND deleted_at IS NOT NULL",
        )
        .bind(file_id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn create_share_link(
        &self,
        token_hash: &str,
        file_id: i64,
        created_by: i64,
        expires_hours: i32,
        max_downloads: i32,
        reason_text: Option<&str>,
    ) -> Result<(i64, DateTime<Utc>), sqlx::Error> {
        let row: (i64, DateTime<Utc>) = sqlx::query_as(
            "INSERT INTO share_links (token_hash, file_id, created_by, expires_at, max_downloads, reason_text) \
             VALUES ($1, $2, $3, now() + make_interval(hours => $4), $5, $6) \
             RETURNING id, expires_at",
        )
        .bind(token_hash)
        .bind(file_id)
        .bind(created_by)
        .bind(expires_hours)
        .bind(max_downloads)
        .bind(reason_text)
        .fetch_one(&self.pool)
        .await?;
        Ok(row)
    }

    pub async fn list_share_links_for_file(
        &self,
        file_id: i64,
    ) -> Result<Vec<ShareLinkRow>, sqlx::Error> {
        sqlx::query_as::<_, ShareLinkRow>(
            "SELECT s.id, s.file_id, f.public_id AS file_public_id, f.original_name AS file_name, \
                    s.created_by, u.username AS creator_username, s.expires_at, s.max_downloads, \
                    s.download_count, s.revoked_at, s.reason_text, s.created_at \
             FROM share_links s \
             JOIN files f ON f.id = s.file_id \
             JOIN users u ON u.id = s.created_by \
             WHERE s.file_id = $1 \
             ORDER BY s.created_at DESC, s.id DESC \
             LIMIT 100",
        )
        .bind(file_id)
        .fetch_all(&self.pool)
        .await
    }

    pub async fn list_share_links_visible_to(
        &self,
        user_id: i64,
        is_admin: bool,
    ) -> Result<Vec<ShareLinkRow>, sqlx::Error> {
        let sql = if is_admin {
            "SELECT s.id, s.file_id, f.public_id AS file_public_id, f.original_name AS file_name, \
                    s.created_by, u.username AS creator_username, s.expires_at, s.max_downloads, \
                    s.download_count, s.revoked_at, s.reason_text, s.created_at \
             FROM share_links s \
             JOIN files f ON f.id = s.file_id \
             JOIN users u ON u.id = s.created_by \
             ORDER BY s.created_at DESC, s.id DESC \
             LIMIT 200"
        } else {
            "SELECT s.id, s.file_id, f.public_id AS file_public_id, f.original_name AS file_name, \
                    s.created_by, u.username AS creator_username, s.expires_at, s.max_downloads, \
                    s.download_count, s.revoked_at, s.reason_text, s.created_at \
             FROM share_links s \
             JOIN files f ON f.id = s.file_id \
             JOIN users u ON u.id = s.created_by \
             WHERE s.created_by = $1 \
             ORDER BY s.created_at DESC, s.id DESC \
             LIMIT 200"
        };
        let mut q = sqlx::query_as::<_, ShareLinkRow>(sql);
        if !is_admin {
            q = q.bind(user_id);
        }
        q.fetch_all(&self.pool).await
    }

    pub async fn find_share_link_with_file(
        &self,
        share_id: i64,
    ) -> Result<Option<(ShareLinkRow, FileListItem)>, sqlx::Error> {
        let link = sqlx::query_as::<_, ShareLinkRow>(
            "SELECT s.id, s.file_id, f.public_id AS file_public_id, f.original_name AS file_name, \
                    s.created_by, u.username AS creator_username, s.expires_at, s.max_downloads, \
                    s.download_count, s.revoked_at, s.reason_text, s.created_at \
             FROM share_links s \
             JOIN files f ON f.id = s.file_id \
             JOIN users u ON u.id = s.created_by \
             WHERE s.id = $1",
        )
        .bind(share_id)
        .fetch_optional(&self.pool)
        .await?;

        let Some(link) = link else {
            return Ok(None);
        };
        let Some(file) = self.find_file_by_public_id(link.file_public_id, true).await? else {
            return Ok(None);
        };
        Ok(Some((link, file)))
    }

    pub async fn revoke_share_link(&self, share_id: i64, revoked_by: i64) -> Result<(), sqlx::Error> {
        sqlx::query(
            "UPDATE share_links SET revoked_at = now(), revoked_by = $2 \
             WHERE id = $1 AND revoked_at IS NULL",
        )
        .bind(share_id)
        .bind(revoked_by)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Atomically locks a share_links row, validates expiry/revocation/download cap and issuer RBAC,
    /// increments `download_count`, and returns download info (or uniform audit denial metadata).
    pub async fn consume_share_link_download(
        &self,
        token_hash: &str,
    ) -> Result<ShareConsumeOutcome, sqlx::Error> {
        let mut tx = self.pool.begin().await?;

        let locked = sqlx::query_as::<_, LockedShareRow>(
            "SELECT s.id AS share_id, s.created_by, s.max_downloads, s.download_count, \
                    s.revoked_at, COALESCE(s.expires_at <= now(), true) AS is_expired, \
                    u.username AS issued_by, u.role AS issuer_role, u.team_id AS issuer_team_id, \
                    u.is_active AS issuer_active, \
                    COALESCE(u.expires_at IS NOT NULL AND u.expires_at < now(), false) AS issuer_expired, \
                    f.id AS file_id, f.original_name, f.stored_name, f.mime, f.size_bytes, \
                    f.access_level, f.team_id AS file_team_id, f.uploaded_by, f.sha256, \
                    f.scan_status, f.exec_content, f.deleted_at, f.purged_at \
             FROM share_links s \
             JOIN users u ON u.id = s.created_by \
             JOIN files f ON f.id = s.file_id \
             WHERE s.token_hash = $1 \
             FOR UPDATE OF s",
        )
        .bind(token_hash)
        .fetch_optional(&mut *tx)
        .await?;

        let Some(row) = locked else {
            tx.rollback().await?;
            return Ok(ShareConsumeOutcome::Denied {
                reason: "not_found",
                target_type: "system",
                target_id: None,
                target_name: None,
                access_level: None,
                detail: json!({}),
            });
        };

        let deny_for_file = |reason: &'static str| ShareConsumeOutcome::Denied {
            reason,
            target_type: "file",
            target_id: Some(row.file_id),
            target_name: Some(row.original_name.clone()),
            access_level: Some(row.access_level.clone()),
            detail: json!({
                "share_id": row.share_id,
                "issued_by": row.issued_by,
            }),
        };

        if row.revoked_at.is_some() {
            tx.rollback().await?;
            return Ok(deny_for_file("revoked"));
        }
        if row.is_expired {
            tx.rollback().await?;
            return Ok(deny_for_file("expired"));
        }
        if row.download_count >= row.max_downloads {
            tx.rollback().await?;
            return Ok(deny_for_file("exhausted"));
        }
        if row.deleted_at.is_some() || row.purged_at.is_some() || row.scan_status != "clean" {
            tx.rollback().await?;
            return Ok(deny_for_file("file_gone"));
        }
        if row.exec_content {
            tx.rollback().await?;
            return Ok(deny_for_file("exec_blocked"));
        }
        if !row.issuer_active || row.issuer_expired {
            tx.rollback().await?;
            return Ok(deny_for_file("issuer_inactive"));
        }

        let perms: Vec<PermissionSpec> = self
            .list_permissions(&row.issuer_role)
            .await?
            .into_iter()
            .map(|p| PermissionSpec {
                access_level: p.access_level,
                can_read: p.can_read,
                can_upload: p.can_upload,
            })
            .collect();

        if !can_read_item(
            &row.issuer_role,
            row.created_by,
            row.issuer_team_id,
            &perms,
            &row.access_level,
            row.file_team_id,
            row.uploaded_by,
        ) || !can_edit_or_delete_item(
            &row.issuer_role,
            row.created_by,
            row.issuer_team_id,
            &row.access_level,
            row.file_team_id,
            row.uploaded_by,
        ) {
            tx.rollback().await?;
            return Ok(deny_for_file("role_not_permitted"));
        }

        let updated = sqlx::query(
            "UPDATE share_links SET download_count = download_count + 1 \
             WHERE id = $1 AND download_count < max_downloads",
        )
        .bind(row.share_id)
        .execute(&mut *tx)
        .await?;

        if updated.rows_affected() != 1 {
            tx.rollback().await?;
            return Ok(deny_for_file("exhausted"));
        }

        tx.commit().await?;

        Ok(ShareConsumeOutcome::Allowed(Box::new(ShareDownloadInfo {
            share_id: row.share_id,
            file_id: row.file_id,
            original_name: row.original_name,
            stored_name: row.stored_name,
            mime: row.mime,
            sha256: row.sha256,
            size_bytes: row.size_bytes,
            access_level: row.access_level,
            issued_by: row.issued_by,
            issuer_id: row.created_by,
            issuer_role: row.issuer_role,
        })))
    }
}

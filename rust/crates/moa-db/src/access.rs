use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Utc};
use serde::Serialize;
use uuid::Uuid;

use crate::models::{FileListItem, FolderRow};
use crate::Database;

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct AccessItemRow {
    pub id: i64,
    pub public_id: Option<Uuid>,
    pub name: String,
    pub access_level: String,
    pub team_id: Option<i64>,
    pub owner_id: i64,
    pub parent_folder_id: Option<i64>,
    pub item_kind: String,
    pub owner_active: bool,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct AccessGrantDetailRow {
    pub can_write: bool,
    pub granted_at: DateTime<Utc>,
    pub folder_id: Option<i64>,
    pub file_id: Option<i64>,
    pub user_id: i64,
    pub username: String,
    pub display_name: Option<String>,
    pub active: bool,
    pub granted_by: String,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct AccessUserLookupRow {
    pub id: i64,
    pub username: String,
    pub display_name: Option<String>,
    pub role: String,
    pub team_id: Option<i64>,
    pub is_active: bool,
}

pub enum AccessUserMatch {
    Ok(AccessUserLookupRow),
    None,
    Ambiguous,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct PeopleCandidateRow {
    pub username: String,
    pub display_name: Option<String>,
    pub role: String,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct MyGrantRow {
    pub can_write: bool,
    pub granted_at: DateTime<Utc>,
    pub folder_id: Option<i64>,
    pub folder_name: Option<String>,
    pub folder_level: Option<String>,
    pub created_by: Option<i64>,
    pub file_id: Option<i64>,
    pub public_id: Option<Uuid>,
    pub original_name: Option<String>,
    pub size_bytes: Option<i64>,
    pub file_level: Option<String>,
    pub uploaded_by: Option<i64>,
    pub scan_status: Option<String>,
    pub exec_content: Option<bool>,
    pub owner_username: String,
    pub owner_display_name: Option<String>,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct AccessRequestListRow {
    pub id: i64,
    pub folder_id: Option<i64>,
    pub file_id: Option<i64>,
    pub requester_id: i64,
    pub want_write: bool,
    pub message: String,
    pub status: String,
    pub created_at: DateTime<Utc>,
    pub decided_at: Option<DateTime<Utc>>,
    pub rq_username: String,
    pub rq_display_name: Option<String>,
    pub rq_role: String,
    pub rq_active: bool,
    pub file_public_id: Option<Uuid>,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct FetchHostRow {
    pub id: i64,
    pub host: String,
    pub note: String,
    pub is_active: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub created_by: String,
}

#[derive(Debug, Clone)]
pub struct FetchHostChangeSpec {
    pub host: String,
    pub active: bool,
    pub note: Option<String>,
}

#[derive(Debug, Clone)]
pub struct AppliedFetchHostChange {
    pub host: String,
    pub is_new: bool,
    pub before: Option<(bool, String)>,
    pub after: (bool, String),
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct FavoriteFileRow {
    pub id: i64,
    pub public_id: Uuid,
    pub original_name: String,
    pub stored_name: String,
    pub ext: String,
    pub mime: String,
    pub size_bytes: i64,
    pub sha256: String,
    pub description: String,
    pub access_level: String,
    pub team_id: Option<i64>,
    pub uploaded_by: i64,
    pub uploader_username: String,
    pub uploader_display_name: Option<String>,
    pub team_name: Option<String>,
    pub folder_id: Option<i64>,
    pub folder_name: Option<String>,
    pub scan_status: String,
    pub exec_content: bool,
    pub program: bool,
    pub sensitive_flags: Vec<String>,
    pub created_at: DateTime<Utc>,
    pub deleted_at: Option<DateTime<Utc>>,
    pub purged_at: Option<DateTime<Utc>>,
    pub favorited_at: DateTime<Utc>,
}

impl From<FavoriteFileRow> for FileListItem {
    fn from(r: FavoriteFileRow) -> Self {
        Self {
            id: r.id,
            public_id: r.public_id,
            original_name: r.original_name,
            stored_name: r.stored_name,
            ext: r.ext,
            mime: r.mime,
            size_bytes: r.size_bytes,
            sha256: r.sha256,
            description: r.description,
            access_level: r.access_level,
            team_id: r.team_id,
            team_name: r.team_name,
            uploaded_by: r.uploaded_by,
            uploader_username: r.uploader_username,
            uploader_display_name: r.uploader_display_name,
            scan_status: r.scan_status,
            exec_content: r.exec_content,
            program: r.program,
            sensitive_flags: r.sensitive_flags,
            created_at: r.created_at,
            deleted_at: r.deleted_at,
            purged_at: r.purged_at,
            folder_id: r.folder_id,
            folder_name: r.folder_name,
        }
    }
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct FavoriteFolderRow {
    pub id: i64,
    pub parent_id: Option<i64>,
    pub name: String,
    pub depth: i32,
    pub access_level: String,
    pub team_id: Option<i64>,
    pub team_name: Option<String>,
    pub created_by: i64,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub favorited_at: DateTime<Utc>,
}

impl From<FavoriteFolderRow> for FolderRow {
    fn from(r: FavoriteFolderRow) -> Self {
        Self {
            id: r.id,
            parent_id: r.parent_id,
            name: r.name,
            depth: r.depth,
            access_level: r.access_level,
            team_id: r.team_id,
            team_name: r.team_name,
            created_by: r.created_by,
            created_at: r.created_at,
            updated_at: r.updated_at,
        }
    }
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct RecentFileRow {
    pub id: i64,
    pub public_id: Uuid,
    pub original_name: String,
    pub stored_name: String,
    pub ext: String,
    pub mime: String,
    pub size_bytes: i64,
    pub sha256: String,
    pub description: String,
    pub access_level: String,
    pub team_id: Option<i64>,
    pub uploaded_by: i64,
    pub uploader_username: String,
    pub uploader_display_name: Option<String>,
    pub team_name: Option<String>,
    pub folder_id: Option<i64>,
    pub folder_name: Option<String>,
    pub scan_status: String,
    pub exec_content: bool,
    pub program: bool,
    pub sensitive_flags: Vec<String>,
    pub created_at: DateTime<Utc>,
    pub deleted_at: Option<DateTime<Utc>>,
    pub purged_at: Option<DateTime<Utc>>,
    pub last_used_at: DateTime<Utc>,
}

impl From<RecentFileRow> for FileListItem {
    fn from(r: RecentFileRow) -> Self {
        Self {
            id: r.id,
            public_id: r.public_id,
            original_name: r.original_name,
            stored_name: r.stored_name,
            ext: r.ext,
            mime: r.mime,
            size_bytes: r.size_bytes,
            sha256: r.sha256,
            description: r.description,
            access_level: r.access_level,
            team_id: r.team_id,
            team_name: r.team_name,
            uploaded_by: r.uploaded_by,
            uploader_username: r.uploader_username,
            uploader_display_name: r.uploader_display_name,
            scan_status: r.scan_status,
            exec_content: r.exec_content,
            program: r.program,
            sensitive_flags: r.sensitive_flags,
            created_at: r.created_at,
            deleted_at: r.deleted_at,
            purged_at: r.purged_at,
            folder_id: r.folder_id,
            folder_name: r.folder_name,
        }
    }
}

pub enum AddFavoriteOutcome {
    Added,
    LimitExceeded,
}

impl Database {
    pub async fn find_access_item(
        &self,
        kind: &str,
        key: &str,
    ) -> Result<Option<AccessItemRow>, sqlx::Error> {
        if kind == "file" {
            let Ok(pid) = Uuid::parse_str(key) else {
                return Ok(None);
            };
            sqlx::query_as::<_, AccessItemRow>(
                "SELECT f.id, f.public_id, f.original_name AS name, f.access_level, f.team_id, \
                        f.uploaded_by AS owner_id, f.folder_id AS parent_folder_id, \
                        'file'::text AS item_kind, \
                        (u.is_active AND (u.expires_at IS NULL OR u.expires_at > now())) AS owner_active \
                 FROM files f \
                 JOIN users u ON u.id = f.uploaded_by \
                 WHERE f.public_id = $1 AND f.deleted_at IS NULL",
            )
            .bind(pid)
            .fetch_optional(&self.pool)
            .await
        } else if kind == "folder" {
            let Ok(fid) = key.parse::<i64>() else {
                return Ok(None);
            };
            if !(1..=999_999_999).contains(&fid) {
                return Ok(None);
            }
            sqlx::query_as::<_, AccessItemRow>(
                "SELECT d.id, NULL::uuid AS public_id, d.name, d.access_level, d.team_id, \
                        d.created_by AS owner_id, d.parent_id AS parent_folder_id, \
                        'folder'::text AS item_kind, \
                        (u.is_active AND (u.expires_at IS NULL OR u.expires_at > now())) AS owner_active \
                 FROM folders d \
                 JOIN users u ON u.id = d.created_by \
                 WHERE d.id = $1",
            )
            .bind(fid)
            .fetch_optional(&self.pool)
            .await
        } else {
            Ok(None)
        }
    }

    pub async fn find_access_item_by_id(
        &self,
        kind: &str,
        id: i64,
    ) -> Result<Option<AccessItemRow>, sqlx::Error> {
        if kind == "file" {
            let pid: Option<Uuid> = sqlx::query_scalar("SELECT public_id FROM files WHERE id = $1")
                .bind(id)
                .fetch_optional(&self.pool)
                .await?;
            match pid {
                Some(u) => self.find_access_item("file", &u.to_string()).await,
                None => Ok(None),
            }
        } else {
            self.find_access_item("folder", &id.to_string()).await
        }
    }

    pub async fn list_access_grants(
        &self,
        kind: &str,
        item_id: i64,
        chain_folder_ids: &[i64],
    ) -> Result<Vec<AccessGrantDetailRow>, sqlx::Error> {
        sqlx::query_as::<_, AccessGrantDetailRow>(
            "SELECT g.can_write, g.granted_at, g.folder_id, g.file_id, \
                    u.id AS user_id, u.username, u.display_name, \
                    (u.is_active AND (u.expires_at IS NULL OR u.expires_at > now())) AS active, \
                    gb.username AS granted_by \
             FROM access_grants g \
             JOIN users u ON u.id = g.user_id \
             JOIN users gb ON gb.id = g.granted_by \
             WHERE ($1 = 'file' AND g.file_id = $2) \
                OR ($1 = 'folder' AND g.folder_id = $2) \
                OR g.folder_id = ANY($3) \
             ORDER BY g.granted_at, g.id",
        )
        .bind(kind)
        .bind(item_id)
        .bind(chain_folder_ids)
        .fetch_all(&self.pool)
        .await
    }

    pub async fn find_active_user_by_who(&self, raw_who: &str) -> Result<AccessUserMatch, sqlx::Error> {
        let who = raw_who.trim();
        if who.is_empty() || who.chars().count() > 64 || who.chars().any(char::is_control) {
            return Ok(AccessUserMatch::None);
        }
        let by_uname = sqlx::query_as::<_, AccessUserLookupRow>(
            "SELECT id, username, display_name, role, team_id, is_active \
             FROM users \
             WHERE username = $1 AND is_active AND (expires_at IS NULL OR expires_at > now())",
        )
        .bind(who.to_ascii_lowercase())
        .fetch_optional(&self.pool)
        .await?;
        if let Some(u) = by_uname {
            return Ok(AccessUserMatch::Ok(u));
        }

        let mut rows = sqlx::query_as::<_, AccessUserLookupRow>(
            "SELECT id, username, display_name, role, team_id, is_active \
             FROM users \
             WHERE display_name = $1 AND is_active AND (expires_at IS NULL OR expires_at > now()) \
             LIMIT 2",
        )
        .bind(who)
        .fetch_all(&self.pool)
        .await?;
        if rows.len() == 1 {
            Ok(AccessUserMatch::Ok(rows.remove(0)))
        } else if rows.len() > 1 {
            Ok(AccessUserMatch::Ambiguous)
        } else {
            Ok(AccessUserMatch::None)
        }
    }

    /// Returns `(changed, previous_can_write)` matching `access_grants.php`.
    pub async fn upsert_access_grant(
        &self,
        kind: &str,
        item_id: i64,
        grantee_id: i64,
        want_write: bool,
        granted_by: i64,
    ) -> Result<(bool, Option<bool>), sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        let cur: Option<bool> = if kind == "file" {
            sqlx::query_scalar(
                "SELECT can_write FROM access_grants WHERE file_id = $1 AND user_id = $2 FOR UPDATE",
            )
            .bind(item_id)
            .bind(grantee_id)
            .fetch_optional(&mut *tx)
            .await?
        } else {
            sqlx::query_scalar(
                "SELECT can_write FROM access_grants WHERE folder_id = $1 AND user_id = $2 FOR UPDATE",
            )
            .bind(item_id)
            .bind(grantee_id)
            .fetch_optional(&mut *tx)
            .await?
        };
        if cur == Some(want_write) {
            tx.commit().await?;
            return Ok((false, cur));
        }

        if kind == "file" {
            sqlx::query(
                "INSERT INTO access_grants (file_id, user_id, can_write, granted_by) \
                 VALUES ($1, $2, $3, $4) \
                 ON CONFLICT (file_id, user_id) WHERE file_id IS NOT NULL \
                 DO UPDATE SET can_write = EXCLUDED.can_write, granted_by = EXCLUDED.granted_by, granted_at = now()",
            )
            .bind(item_id)
            .bind(grantee_id)
            .bind(want_write)
            .bind(granted_by)
            .execute(&mut *tx)
            .await?;
        } else {
            sqlx::query(
                "INSERT INTO access_grants (folder_id, user_id, can_write, granted_by) \
                 VALUES ($1, $2, $3, $4) \
                 ON CONFLICT (folder_id, user_id) WHERE folder_id IS NOT NULL \
                 DO UPDATE SET can_write = EXCLUDED.can_write, granted_by = EXCLUDED.granted_by, granted_at = now()",
            )
            .bind(item_id)
            .bind(grantee_id)
            .bind(want_write)
            .bind(granted_by)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok((true, cur))
    }

    pub async fn delete_access_grant(
        &self,
        kind: &str,
        item_id: i64,
        grantee_id: i64,
    ) -> Result<Option<(Option<String>, bool)>, sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        let gone: Option<bool> = if kind == "file" {
            sqlx::query_scalar(
                "DELETE FROM access_grants WHERE file_id = $1 AND user_id = $2 RETURNING can_write",
            )
            .bind(item_id)
            .bind(grantee_id)
            .fetch_optional(&mut *tx)
            .await?
        } else {
            sqlx::query_scalar(
                "DELETE FROM access_grants WHERE folder_id = $1 AND user_id = $2 RETURNING can_write",
            )
            .bind(item_id)
            .bind(grantee_id)
            .fetch_optional(&mut *tx)
            .await?
        };
        let Some(was_write) = gone else {
            tx.rollback().await?;
            return Ok(None);
        };
        let uname: Option<String> = sqlx::query_scalar("SELECT username FROM users WHERE id = $1")
            .bind(grantee_id)
            .fetch_optional(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(Some((uname, was_write)))
    }

    pub async fn list_my_direct_grants(&self, user_id: i64) -> Result<Vec<MyGrantRow>, sqlx::Error> {
        sqlx::query_as::<_, MyGrantRow>(
            "SELECT g.can_write, g.granted_at, \
                    g.folder_id, d.name AS folder_name, d.access_level AS folder_level, d.created_by, \
                    g.file_id, f.public_id, f.original_name, f.size_bytes, f.access_level AS file_level, f.uploaded_by, \
                    f.scan_status, f.exec_content, \
                    ou.username AS owner_username, ou.display_name AS owner_display_name \
             FROM access_grants g \
             LEFT JOIN folders d ON d.id = g.folder_id \
             LEFT JOIN files f ON f.id = g.file_id AND f.deleted_at IS NULL \
             JOIN users ou ON ou.id = COALESCE(d.created_by, f.uploaded_by) \
             WHERE g.user_id = $1 \
               AND ((g.folder_id IS NOT NULL AND d.access_level = 'private') \
                    OR (g.file_id IS NOT NULL AND f.access_level = 'private')) \
             ORDER BY g.granted_at DESC, g.id DESC \
             LIMIT 200",
        )
        .bind(user_id)
        .fetch_all(&self.pool)
        .await
    }

    pub async fn people_candidates(
        &self,
        q: &str,
        limit: i64,
        exclude_id: i64,
    ) -> Result<Vec<PeopleCandidateRow>, sqlx::Error> {
        if q.is_empty() {
            return Ok(Vec::new());
        }
        let like = moa_core::search_text::like_pattern(q);
        sqlx::query_as::<_, PeopleCandidateRow>(
            "SELECT username, display_name, role \
             FROM users \
             WHERE is_active = true \
               AND (username ILIKE $1 ESCAPE '#' OR display_name ILIKE $1 ESCAPE '#') \
               AND id IS DISTINCT FROM $2 \
             ORDER BY username \
             LIMIT $3",
        )
        .bind(like)
        .bind(exclude_id)
        .bind(limit)
        .fetch_all(&self.pool)
        .await
    }

    pub async fn count_today_access_requests(&self, user_id: i64) -> Result<i64, sqlx::Error> {
        sqlx::query_scalar(
            "SELECT COUNT(*) FROM audit_logs \
             WHERE actor_id = $1 AND action = 'access.request' \
               AND happened_at > now() - interval '24 hours'",
        )
        .bind(user_id)
        .fetch_one(&self.pool)
        .await
    }

    pub async fn list_active_admin_ids(&self) -> Result<Vec<i64>, sqlx::Error> {
        sqlx::query_scalar(
            "SELECT id FROM users \
             WHERE role = 'Admin' AND is_active AND (expires_at IS NULL OR expires_at > now()) \
             ORDER BY id",
        )
        .fetch_all(&self.pool)
        .await
    }

    pub async fn create_access_request_tx(
        &self,
        kind: &str,
        item_id: i64,
        requester_id: i64,
        want_write: bool,
        message: &str,
        host_ids: &[i64],
    ) -> Result<Option<i64>, sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        let new_id: Option<i64> = if kind == "file" {
            sqlx::query_scalar(
                "INSERT INTO access_requests (file_id, requester_id, want_write, message) \
                 VALUES ($1, $2, $3, $4) \
                 ON CONFLICT (file_id, requester_id) WHERE file_id IS NOT NULL AND status = 'pending' DO NOTHING \
                 RETURNING id",
            )
            .bind(item_id)
            .bind(requester_id)
            .bind(want_write)
            .bind(message)
            .fetch_optional(&mut *tx)
            .await?
        } else {
            sqlx::query_scalar(
                "INSERT INTO access_requests (folder_id, requester_id, want_write, message) \
                 VALUES ($1, $2, $3, $4) \
                 ON CONFLICT (folder_id, requester_id) WHERE folder_id IS NOT NULL AND status = 'pending' DO NOTHING \
                 RETURNING id",
            )
            .bind(item_id)
            .bind(requester_id)
            .bind(want_write)
            .bind(message)
            .fetch_optional(&mut *tx)
            .await?
        };
        let Some(req_id) = new_id else {
            tx.rollback().await?;
            return Ok(None);
        };
        for &hid in host_ids {
            if hid > 0 && hid != requester_id {
                sqlx::query(
                    "INSERT INTO community.notifications (user_id, kind, actor_id, access_request_id) \
                     VALUES ($1, 'access_request', $2, $3)",
                )
                .bind(hid)
                .bind(requester_id)
                .bind(req_id)
                .execute(&mut *tx)
                .await?;
            }
        }
        tx.commit().await?;
        Ok(Some(req_id))
    }

    pub async fn count_pending_access_requests_for_host(
        &self,
        user_id: i64,
        is_admin: bool,
    ) -> Result<i64, sqlx::Error> {
        sqlx::query_scalar(
            "SELECT COUNT(*) \
             FROM access_requests r \
             LEFT JOIN files f ON f.id = r.file_id \
             LEFT JOIN folders d ON d.id = r.folder_id \
             JOIN users o ON o.id = COALESCE(f.uploaded_by, d.created_by) \
             WHERE r.status = 'pending' \
               AND (f.id IS NULL OR f.deleted_at IS NULL) \
               AND ((o.id = $1 AND o.is_active AND (o.expires_at IS NULL OR o.expires_at > now())) \
                    OR ($2 AND NOT (o.is_active AND (o.expires_at IS NULL OR o.expires_at > now()))))",
        )
        .bind(user_id)
        .bind(is_admin)
        .fetch_one(&self.pool)
        .await
    }

    pub async fn list_access_requests(
        &self,
        user_id: i64,
        is_admin: bool,
        box_kind: &str,
    ) -> Result<Vec<AccessRequestListRow>, sqlx::Error> {
        if box_kind == "in" {
            sqlx::query_as::<_, AccessRequestListRow>(
                "SELECT r.id, r.folder_id, r.file_id, r.requester_id, r.want_write, r.message, r.status, \
                        r.created_at, r.decided_at, \
                        rq.username AS rq_username, rq.display_name AS rq_display_name, rq.role AS rq_role, \
                        (rq.is_active AND (rq.expires_at IS NULL OR rq.expires_at > now())) AS rq_active, \
                        f.public_id AS file_public_id \
                 FROM access_requests r \
                 JOIN users rq ON rq.id = r.requester_id \
                 LEFT JOIN files f ON f.id = r.file_id \
                 LEFT JOIN folders d ON d.id = r.folder_id \
                 JOIN users o ON o.id = COALESCE(f.uploaded_by, d.created_by) \
                 WHERE (f.id IS NULL OR f.deleted_at IS NULL) \
                   AND ((o.id = $1 AND o.is_active AND (o.expires_at IS NULL OR o.expires_at > now())) \
                        OR ($2 AND NOT (o.is_active AND (o.expires_at IS NULL OR o.expires_at > now())))) \
                   AND (r.status = 'pending' OR r.created_at > now() - interval '30 days') \
                 ORDER BY (r.status = 'pending') DESC, r.created_at DESC, r.id DESC \
                 LIMIT 100",
            )
            .bind(user_id)
            .bind(is_admin)
            .fetch_all(&self.pool)
            .await
        } else {
            sqlx::query_as::<_, AccessRequestListRow>(
                "SELECT r.id, r.folder_id, r.file_id, r.requester_id, r.want_write, r.message, r.status, \
                        r.created_at, r.decided_at, \
                        rq.username AS rq_username, rq.display_name AS rq_display_name, rq.role AS rq_role, \
                        (rq.is_active AND (rq.expires_at IS NULL OR rq.expires_at > now())) AS rq_active, \
                        f.public_id AS file_public_id \
                 FROM access_requests r \
                 JOIN users rq ON rq.id = r.requester_id \
                 LEFT JOIN files f ON f.id = r.file_id \
                 WHERE r.requester_id = $1 \
                   AND (r.status = 'pending' OR r.created_at > now() - interval '30 days') \
                 ORDER BY (r.status = 'pending') DESC, r.created_at DESC, r.id DESC \
                 LIMIT 100",
            )
            .bind(user_id)
            .fetch_all(&self.pool)
            .await
        }
    }

    pub async fn find_access_request_by_id(
        &self,
        req_id: i64,
    ) -> Result<Option<AccessRequestListRow>, sqlx::Error> {
        sqlx::query_as::<_, AccessRequestListRow>(
            "SELECT r.id, r.folder_id, r.file_id, r.requester_id, r.want_write, r.message, r.status, \
                    r.created_at, r.decided_at, \
                    rq.username AS rq_username, rq.display_name AS rq_display_name, rq.role AS rq_role, \
                    (rq.is_active AND (rq.expires_at IS NULL OR rq.expires_at > now())) AS rq_active, \
                    f.public_id AS file_public_id \
             FROM access_requests r \
             JOIN users rq ON rq.id = r.requester_id \
             LEFT JOIN files f ON f.id = r.file_id \
             WHERE r.id = $1",
        )
        .bind(req_id)
        .fetch_optional(&self.pool)
        .await
    }

    pub async fn cancel_access_request(&self, req_id: i64, me: i64) -> Result<bool, sqlx::Error> {
        let res = sqlx::query(
            "UPDATE access_requests SET status = 'cancelled', decided_by = $2, decided_at = now() \
             WHERE id = $1 AND requester_id = $2 AND status = 'pending'",
        )
        .bind(req_id)
        .bind(me)
        .execute(&self.pool)
        .await?;
        Ok(res.rows_affected() == 1)
    }

    pub async fn decide_access_request_tx(
        &self,
        req_id: i64,
        kind: &str,
        item_id: i64,
        requester_id: i64,
        decider_id: i64,
        decision: &str,
    ) -> Result<bool, sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        let row_status: Option<String> = sqlx::query_scalar(
            "SELECT status FROM access_requests WHERE id = $1 FOR UPDATE",
        )
        .bind(req_id)
        .fetch_optional(&mut *tx)
        .await?;
        if row_status.as_deref() != Some("pending") {
            tx.rollback().await?;
            return Ok(false);
        }

        if decision != "reject" {
            let write = decision == "approve_write";
            if kind == "file" {
                sqlx::query(
                    "INSERT INTO access_grants (file_id, user_id, can_write, granted_by) \
                     VALUES ($1, $2, $3, $4) \
                     ON CONFLICT (file_id, user_id) WHERE file_id IS NOT NULL \
                     DO UPDATE SET can_write = access_grants.can_write OR EXCLUDED.can_write",
                )
                .bind(item_id)
                .bind(requester_id)
                .bind(write)
                .bind(decider_id)
                .execute(&mut *tx)
                .await?;
            } else {
                sqlx::query(
                    "INSERT INTO access_grants (folder_id, user_id, can_write, granted_by) \
                     VALUES ($1, $2, $3, $4) \
                     ON CONFLICT (folder_id, user_id) WHERE folder_id IS NOT NULL \
                     DO UPDATE SET can_write = access_grants.can_write OR EXCLUDED.can_write",
                )
                .bind(item_id)
                .bind(requester_id)
                .bind(write)
                .bind(decider_id)
                .execute(&mut *tx)
                .await?;
            }
        }

        let new_status = if decision == "reject" { "rejected" } else { "approved" };
        sqlx::query(
            "UPDATE access_requests SET status = $2, decided_by = $3, decided_at = now() WHERE id = $1",
        )
        .bind(req_id)
        .bind(new_status)
        .bind(decider_id)
        .execute(&mut *tx)
        .await?;

        if requester_id != decider_id {
            sqlx::query(
                "INSERT INTO community.notifications (user_id, kind, actor_id, access_request_id) \
                 VALUES ($1, 'access_decided', $2, $3)",
            )
            .bind(requester_id)
            .bind(decider_id)
            .bind(req_id)
            .execute(&mut *tx)
            .await?;
        }

        tx.commit().await?;
        Ok(true)
    }

    pub async fn list_favorite_files(&self, user_id: i64) -> Result<Vec<FavoriteFileRow>, sqlx::Error> {
        sqlx::query_as::<_, FavoriteFileRow>(
            "SELECT f.id, f.public_id, f.original_name, f.stored_name, f.ext, f.mime, \
                    f.size_bytes, f.sha256, f.description, f.access_level, f.team_id, \
                    f.uploaded_by, u.username AS uploader_username, \
                    u.display_name AS uploader_display_name, t.name AS team_name, \
                    f.folder_id, fo.name AS folder_name, f.scan_status, f.exec_content, \
                    f.program, f.sensitive_flags, f.created_at, f.deleted_at, f.purged_at, \
                    fav.created_at AS favorited_at \
             FROM file_favorites fav \
             JOIN files f ON f.id = fav.file_id \
             JOIN users u ON u.id = f.uploaded_by \
             LEFT JOIN teams t ON t.id = f.team_id \
             LEFT JOIN folders fo ON fo.id = f.folder_id \
             WHERE fav.user_id = $1 AND f.deleted_at IS NULL AND f.purged_at IS NULL \
             ORDER BY fav.created_at ASC, f.id ASC \
             LIMIT 200",
        )
        .bind(user_id)
        .fetch_all(&self.pool)
        .await
    }

    pub async fn add_file_favorite(
        &self,
        user_id: i64,
        file_id: i64,
        acting: bool,
        visible_file_ids: &[i64],
    ) -> Result<AddFavoriteOutcome, sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        sqlx::query("SELECT pg_advisory_xact_lock(hashtext('tbox.file_favorites'), $1::int)")
            .bind((user_id % 2_147_483_647) as i32)
            .execute(&mut *tx)
            .await?;
        let exists: Option<i32> = sqlx::query_scalar(
            "SELECT 1 FROM file_favorites WHERE user_id = $1 AND file_id = $2",
        )
        .bind(user_id)
        .bind(file_id)
        .fetch_optional(&mut *tx)
        .await?;
        if exists.is_some() {
            tx.commit().await?;
            return Ok(AddFavoriteOutcome::Added);
        }

        let mut count: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM file_favorites WHERE user_id = $1")
                .bind(user_id)
                .fetch_one(&mut *tx)
                .await?;
        if count >= 200 && !acting {
            sqlx::query(
                "DELETE FROM file_favorites WHERE user_id = $1 AND NOT (file_id = ANY($2))",
            )
            .bind(user_id)
            .bind(visible_file_ids)
            .execute(&mut *tx)
            .await?;
            count = sqlx::query_scalar("SELECT COUNT(*) FROM file_favorites WHERE user_id = $1")
                .bind(user_id)
                .fetch_one(&mut *tx)
                .await?;
        }
        if count >= 200 {
            tx.rollback().await?;
            return Ok(AddFavoriteOutcome::LimitExceeded);
        }
        sqlx::query(
            "INSERT INTO file_favorites (user_id, file_id) VALUES ($1, $2) ON CONFLICT DO NOTHING",
        )
        .bind(user_id)
        .bind(file_id)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(AddFavoriteOutcome::Added)
    }

    pub async fn remove_file_favorite(
        &self,
        user_id: i64,
        public_id: Uuid,
    ) -> Result<(), sqlx::Error> {
        sqlx::query(
            "DELETE FROM file_favorites fav USING files f \
             WHERE f.id = fav.file_id AND f.public_id = $1 AND fav.user_id = $2",
        )
        .bind(public_id)
        .bind(user_id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn list_favorite_folders(
        &self,
        user_id: i64,
    ) -> Result<Vec<FavoriteFolderRow>, sqlx::Error> {
        sqlx::query_as::<_, FavoriteFolderRow>(
            "SELECT d.id, d.parent_id, d.name, d.depth, d.access_level, d.team_id, \
                    t.name AS team_name, d.created_by, d.created_at, d.updated_at, \
                    fav.created_at AS favorited_at \
             FROM folder_favorites fav \
             JOIN folders d ON d.id = fav.folder_id \
             LEFT JOIN teams t ON t.id = d.team_id \
             WHERE fav.user_id = $1 \
             ORDER BY fav.created_at ASC, d.id ASC \
             LIMIT 50",
        )
        .bind(user_id)
        .fetch_all(&self.pool)
        .await
    }

    pub async fn add_folder_favorite(
        &self,
        user_id: i64,
        folder_id: i64,
        acting: bool,
        visible_folder_ids: &[i64],
    ) -> Result<AddFavoriteOutcome, sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        sqlx::query("SELECT pg_advisory_xact_lock(hashtext('tbox.folder_favorites'), $1::int)")
            .bind((user_id % 2_147_483_647) as i32)
            .execute(&mut *tx)
            .await?;
        let exists: Option<i32> = sqlx::query_scalar(
            "SELECT 1 FROM folder_favorites WHERE user_id = $1 AND folder_id = $2",
        )
        .bind(user_id)
        .bind(folder_id)
        .fetch_optional(&mut *tx)
        .await?;
        if exists.is_some() {
            tx.commit().await?;
            return Ok(AddFavoriteOutcome::Added);
        }

        let mut count: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM folder_favorites WHERE user_id = $1")
                .bind(user_id)
                .fetch_one(&mut *tx)
                .await?;
        if count >= 50 && !acting {
            sqlx::query(
                "DELETE FROM folder_favorites WHERE user_id = $1 AND NOT (folder_id = ANY($2))",
            )
            .bind(user_id)
            .bind(visible_folder_ids)
            .execute(&mut *tx)
            .await?;
            count = sqlx::query_scalar("SELECT COUNT(*) FROM folder_favorites WHERE user_id = $1")
                .bind(user_id)
                .fetch_one(&mut *tx)
                .await?;
        }
        if count >= 50 {
            tx.rollback().await?;
            return Ok(AddFavoriteOutcome::LimitExceeded);
        }
        sqlx::query(
            "INSERT INTO folder_favorites (user_id, folder_id) VALUES ($1, $2) ON CONFLICT DO NOTHING",
        )
        .bind(user_id)
        .bind(folder_id)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(AddFavoriteOutcome::Added)
    }

    pub async fn remove_folder_favorite(
        &self,
        user_id: i64,
        folder_id: i64,
    ) -> Result<(), sqlx::Error> {
        sqlx::query("DELETE FROM folder_favorites WHERE user_id = $1 AND folder_id = $2")
            .bind(user_id)
            .bind(folder_id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn list_recent_files(&self, user_id: i64) -> Result<Vec<RecentFileRow>, sqlx::Error> {
        sqlx::query_as::<_, RecentFileRow>(
            "SELECT f.id, f.public_id, f.original_name, f.stored_name, f.ext, f.mime, \
                    f.size_bytes, f.sha256, f.description, f.access_level, f.team_id, \
                    f.uploaded_by, u.username AS uploader_username, \
                    u.display_name AS uploader_display_name, t.name AS team_name, \
                    f.folder_id, fo.name AS folder_name, f.scan_status, f.exec_content, \
                    f.program, f.sensitive_flags, f.created_at, f.deleted_at, f.purged_at, \
                    r.last_at AS last_used_at \
             FROM (SELECT a.target_id AS fid, max(a.happened_at) AS last_at \
                   FROM audit_logs a \
                   WHERE a.actor_id = $1 \
                     AND a.happened_at > now() - interval '30 days' \
                     AND a.action IN ('file.download', 'file.preview') \
                     AND a.result = 'allow' \
                     AND a.target_type = 'file' \
                     AND a.target_id IS NOT NULL \
                   GROUP BY a.target_id) r \
             JOIN files f ON f.id = r.fid \
             JOIN users u ON u.id = f.uploaded_by \
             LEFT JOIN teams t ON t.id = f.team_id \
             LEFT JOIN folders fo ON fo.id = f.folder_id \
             WHERE f.deleted_at IS NULL AND f.purged_at IS NULL \
             ORDER BY r.last_at DESC, f.id DESC \
             LIMIT 20",
        )
        .bind(user_id)
        .fetch_all(&self.pool)
        .await
    }

    pub async fn count_hourly_fetch_attempts(&self, user_id: i64) -> Result<i64, sqlx::Error> {
        sqlx::query_scalar(
            "SELECT COUNT(*) FROM audit_logs \
             WHERE actor_id = $1 AND action = 'file.fetch' \
               AND happened_at > now() - interval '1 hour'",
        )
        .bind(user_id)
        .fetch_one(&self.pool)
        .await
    }

    pub async fn list_fetch_hosts(&self) -> Result<Vec<FetchHostRow>, sqlx::Error> {
        sqlx::query_as::<_, FetchHostRow>(
            "SELECT f.id, f.host, COALESCE(f.note, '') AS note, f.is_active, \
                    f.created_at, f.updated_at, COALESCE(u.username, '') AS created_by \
             FROM fetch_hosts f \
             LEFT JOIN users u ON u.id = f.created_by \
             ORDER BY f.host ASC",
        )
        .fetch_all(&self.pool)
        .await
    }

    pub async fn list_active_fetch_host_names(&self) -> Result<Vec<String>, sqlx::Error> {
        let raw: Vec<String> =
            sqlx::query_scalar("SELECT host FROM fetch_hosts WHERE is_active ORDER BY host")
                .fetch_all(&self.pool)
                .await?;
        Ok(raw
            .into_iter()
            .map(|h| h.trim().to_ascii_lowercase())
            .filter(|h| !h.is_empty() && !h.contains('*') && moa_core::fetch_guard::is_valid_fetch_host_format(h))
            .collect())
    }

    pub async fn apply_fetch_host_changes_tx(
        &self,
        actor_id: i64,
        changes: &[FetchHostChangeSpec],
    ) -> Result<Vec<AppliedFetchHostChange>, sqlx::Error> {
        let existing_rows: Vec<(String, Option<String>, bool)> =
            sqlx::query_as("SELECT host, note, is_active FROM fetch_hosts")
                .fetch_all(&self.pool)
                .await?;
        let mut current: HashMap<String, (String, bool)> = HashMap::new();
        for (h, n, a) in existing_rows {
            current.insert(h, (n.unwrap_or_default(), a));
        }

        let mut applied = Vec::new();
        for c in changes {
            if let Some((old_note, old_active)) = current.get(&c.host) {
                let after_note = c.note.clone().unwrap_or_else(|| old_note.clone());
                if *old_active == c.active && *old_note == after_note {
                    continue;
                }
                applied.push(AppliedFetchHostChange {
                    host: c.host.clone(),
                    is_new: false,
                    before: Some((*old_active, old_note.clone())),
                    after: (c.active, after_note),
                });
            } else {
                applied.push(AppliedFetchHostChange {
                    host: c.host.clone(),
                    is_new: true,
                    before: None,
                    after: (c.active, c.note.clone().unwrap_or_default()),
                });
            }
        }
        if applied.is_empty() {
            return Ok(applied);
        }

        let mut tx = self.pool.begin().await?;
        for c in &applied {
            if c.is_new {
                sqlx::query(
                    "INSERT INTO fetch_hosts (host, note, is_active, created_by) VALUES ($1, $2, $3, $4)",
                )
                .bind(&c.host)
                .bind(&c.after.1)
                .bind(c.after.0)
                .bind(actor_id)
                .execute(&mut *tx)
                .await?;
            } else {
                sqlx::query(
                    "UPDATE fetch_hosts SET is_active = $2, note = $3, updated_at = now() WHERE host = $1",
                )
                .bind(&c.host)
                .bind(c.after.0)
                .bind(&c.after.1)
                .execute(&mut *tx)
                .await?;
            }
        }
        tx.commit().await?;
        Ok(applied)
    }

    pub fn build_folder_path_map(folders: &[FolderRow], visible_ids: &HashSet<i64>) -> HashMap<i64, (Option<i64>, String, String, bool)> {
        let mut map = HashMap::new();
        for f in folders {
            map.insert(
                f.id,
                (
                    f.parent_id,
                    f.name.clone(),
                    f.access_level.clone(),
                    visible_ids.contains(&f.id),
                ),
            );
        }
        map
    }

    pub fn format_folder_cells(
        map: &HashMap<i64, (Option<i64>, String, String, bool)>,
        folder_id: Option<i64>,
    ) -> (Option<i64>, Option<String>) {
        let Some(fid) = folder_id else {
            return (None, None);
        };
        let Some((_, _, _, vis)) = map.get(&fid) else {
            return (None, None);
        };
        let mut chain = Vec::new();
        let mut cur = fid;
        for _ in 0..10 {
            let Some((parent, _, _, _)) = map.get(&cur) else {
                break;
            };
            chain.push(cur);
            if let Some(p) = parent {
                cur = *p;
            } else {
                break;
            }
        }
        chain.reverse();
        let mut parts = Vec::new();
        let mut hidden = false;
        for id in chain {
            if let Some((_, name, _, v)) = map.get(&id) {
                if *v {
                    parts.push(name.as_str());
                    hidden = false;
                } else if !hidden {
                    parts.push("…");
                    hidden = true;
                }
            }
        }
        let path_text = if parts.is_empty() {
            None
        } else {
            Some(parts.join(" / "))
        };
        if *vis {
            (Some(fid), path_text)
        } else {
            (None, path_text)
        }
    }
}

use std::path::Path;

use chrono::{DateTime, Utc};
use moa_core::authz::PermissionCellDiff;
use moa_core::security::classify_audit_origin;
use serde::Serialize;
use sqlx::{Postgres, QueryBuilder};

use crate::audit::AuditInput;
use crate::models::PermissionRow;
use crate::Database;

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct AdminUserItem {
    pub id: i64,
    pub username: String,
    pub display_name: Option<String>,
    pub role: String,
    pub team_id: Option<i64>,
    pub team_name: Option<String>,
    pub is_active: bool,
    pub expires_at: Option<DateTime<Utc>>,
    pub is_expired: bool,
    pub mfa_enabled: bool,
    pub is_locked: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub is_self: bool,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct OrgTeamItem {
    pub id: i64,
    pub name: String,
    pub is_active: bool,
    pub member_count: i64,
    pub manager_count: i64,
    pub file_count: i64,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct TeamMemberItem {
    pub id: i64,
    pub username: String,
    pub display_name: Option<String>,
    pub role: String,
    pub is_active: bool,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct AdminShareRow {
    pub id: i64,
    pub file_name: String,
    pub issued_by: String,
    pub expires_at: DateTime<Utc>,
    pub max_downloads: i32,
    pub download_count: i32,
    pub revoked_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub reason_text: Option<String>,
    pub is_expired: bool,
}

#[derive(Debug, Default, Clone)]
pub struct AuditQueryFilters {
    pub actor: Option<String>,
    pub login_ref: Option<String>,
    pub from: Option<DateTime<Utc>>,
    pub to: Option<DateTime<Utc>>,
    pub ip: Option<String>,
    pub target: Option<String>,
    pub level: Option<String>,
    pub action: Option<String>,
    pub result: Option<String>,
    pub reason: Option<String>,
    pub granted_by: Option<String>,
}

#[derive(Debug, Clone, sqlx::FromRow)]
struct AuditDbRow {
    pub id: i64,
    pub happened_at: DateTime<Utc>,
    pub actor_name: Option<String>,
    pub actor_role: Option<String>,
    pub action: String,
    pub target_type: Option<String>,
    pub target_name: Option<String>,
    pub access_level: Option<String>,
    pub result: String,
    pub reason: Option<String>,
    pub ip: Option<String>,
    pub user_agent: Option<String>,
    pub request_id: String,
    pub detail: Option<serde_json::Value>,
    pub summary: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct AuditItemOut {
    pub id: i64,
    pub happened_at: DateTime<Utc>,
    pub actor_name: Option<String>,
    pub actor_role: Option<String>,
    pub action: String,
    pub target_type: Option<String>,
    pub target_name: Option<String>,
    pub access_level: Option<String>,
    pub result: String,
    pub reason: Option<String>,
    pub ip: Option<String>,
    pub user_agent: Option<String>,
    pub request_id: String,
    pub detail: Option<serde_json::Value>,
    pub summary: String,
    pub origin: &'static str,
    pub origin_hint: Option<&'static str>,
}

impl Database {
    pub async fn list_users_page(
        &self,
        page: i64,
        per_page: i64,
        viewer_id: i64,
    ) -> Result<(Vec<AdminUserItem>, i64), sqlx::Error> {
        let safe_page = page.max(1);
        let safe_limit = per_page.clamp(1, 50);
        let offset = (safe_page - 1) * safe_limit;

        let total: i64 = sqlx::query_scalar("SELECT count(*) FROM users")
            .fetch_one(&self.pool)
            .await?;

        let rows = sqlx::query_as::<_, AdminUserItem>(
            "SELECT u.id, u.username, u.display_name, u.role, u.team_id, t.name AS team_name, \
                    u.is_active, u.expires_at, \
                    (u.expires_at IS NOT NULL AND u.expires_at < now()) AS is_expired, \
                    u.mfa_enabled, \
                    (u.locked_until IS NOT NULL AND u.locked_until > now()) AS is_locked, \
                    u.created_at, u.updated_at, \
                    (u.id = $3) AS is_self \
             FROM users u \
             LEFT JOIN teams t ON t.id = u.team_id \
             ORDER BY u.id ASC \
             LIMIT $1 OFFSET $2",
        )
        .bind(safe_limit)
        .bind(offset)
        .bind(viewer_id)
        .fetch_all(&self.pool)
        .await?;

        Ok((rows, total))
    }

    pub async fn username_exists_ci(&self, username: &str) -> Result<bool, sqlx::Error> {
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM users WHERE lower(username) = lower($1))")
            .bind(username)
            .fetch_one(&self.pool)
            .await
    }

    pub async fn active_team_exists(&self, team_id: i64) -> Result<bool, sqlx::Error> {
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM teams WHERE id = $1 AND is_active)")
            .bind(team_id)
            .fetch_one(&self.pool)
            .await
    }

    pub async fn count_other_active_admins(&self, exclude_user_id: i64) -> Result<i64, sqlx::Error> {
        sqlx::query_scalar(
            "SELECT count(*) FROM users \
             WHERE role = 'Admin' AND is_active \
               AND (expires_at IS NULL OR expires_at > now()) \
               AND id <> $1",
        )
        .bind(exclude_user_id)
        .fetch_one(&self.pool)
        .await
    }

    pub async fn create_user_with_temp_password(
        &self,
        username: &str,
        password_hash: &str,
        role: &str,
        team_id: Option<i64>,
        expires_at: Option<DateTime<Utc>>,
        display_name: Option<&str>,
    ) -> Result<i64, sqlx::Error> {
        sqlx::query_scalar(
            "INSERT INTO users \
             (username, password_hash, role, team_id, expires_at, \
              must_change_password, mfa_setup_required, display_name, temp_password_issued_at) \
             VALUES ($1, $2, $3, $4, $5, true, true, $6, now()) \
             RETURNING id",
        )
        .bind(username)
        .bind(password_hash)
        .bind(role)
        .bind(team_id)
        .bind(expires_at)
        .bind(display_name)
        .fetch_one(&self.pool)
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn update_user_admin(
        &self,
        user_id: i64,
        username: &str,
        display_name: Option<&str>,
        role: &str,
        team_id: Option<i64>,
        is_active: bool,
        expires_at: Option<DateTime<Utc>>,
        revoke_sessions: bool,
        admin_id: i64,
        revoke_passkey_reason: Option<&str>,
    ) -> Result<u64, sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        sqlx::query(
            "UPDATE users \
             SET username = $2, display_name = $3, role = $4, team_id = $5, \
                 is_active = $6, expires_at = $7, updated_at = now() \
             WHERE id = $1",
        )
        .bind(user_id)
        .bind(username)
        .bind(display_name)
        .bind(role)
        .bind(team_id)
        .bind(is_active)
        .bind(expires_at)
        .execute(&mut *tx)
        .await?;

        if let Some(reason) = revoke_passkey_reason {
            sqlx::query(
                "UPDATE passkeys \
                 SET revoked_at = now(), revoked_by = $2, revoke_reason = $3 \
                 WHERE user_id = $1 AND revoked_at IS NULL",
            )
            .bind(user_id)
            .bind(admin_id)
            .bind(reason)
            .execute(&mut *tx)
            .await?;
        }

        if role != "Admin" || !is_active {
            sqlx::query(
                "UPDATE alert_push_subscriptions \
                 SET revoked_at = now(), revoked_reason = 'not_admin' \
                 WHERE user_id = $1 AND revoked_at IS NULL",
            )
            .bind(user_id)
            .execute(&mut *tx)
            .await?;
        }

        let revoked = if revoke_sessions {
            sqlx::query("DELETE FROM sessions WHERE user_id = $1")
                .bind(user_id)
                .execute(&mut *tx)
                .await?
                .rows_affected()
        } else {
            0
        };

        tx.commit().await?;
        Ok(revoked)
    }

    pub async fn reset_user_password(
        &self,
        user_id: i64,
        new_hash: &str,
        admin_id: i64,
    ) -> Result<u64, sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        sqlx::query(
            "UPDATE users \
             SET password_hash = $2, must_change_password = true, \
                 temp_password_issued_at = now(), failed_count = 0, locked_until = NULL, \
                 updated_at = now() \
             WHERE id = $1",
        )
        .bind(user_id)
        .bind(new_hash)
        .execute(&mut *tx)
        .await?;

        sqlx::query(
            "UPDATE passkeys \
             SET revoked_at = now(), revoked_by = $2, revoke_reason = 'password_reset' \
             WHERE user_id = $1 AND revoked_at IS NULL",
        )
        .bind(user_id)
        .bind(admin_id)
        .execute(&mut *tx)
        .await?;

        let revoked = sqlx::query("DELETE FROM sessions WHERE user_id = $1")
            .bind(user_id)
            .execute(&mut *tx)
            .await?
            .rows_affected();

        tx.commit().await?;
        Ok(revoked)
    }

    pub async fn reset_user_mfa(&self, user_id: i64, admin_id: i64) -> Result<u64, sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        sqlx::query(
            "UPDATE users \
             SET mfa_secret = NULL, mfa_enabled = false, mfa_last_step = NULL, \
                 mfa_setup_required = true, mfa_recovery_required = true, updated_at = now() \
             WHERE id = $1",
        )
        .bind(user_id)
        .execute(&mut *tx)
        .await?;

        sqlx::query(
            "UPDATE passkeys \
             SET revoked_at = now(), revoked_by = $2, revoke_reason = 'mfa_reset' \
             WHERE user_id = $1 AND revoked_at IS NULL",
        )
        .bind(user_id)
        .bind(admin_id)
        .execute(&mut *tx)
        .await?;

        let revoked = sqlx::query("DELETE FROM sessions WHERE user_id = $1")
            .bind(user_id)
            .execute(&mut *tx)
            .await?
            .rows_affected();

        tx.commit().await?;
        Ok(revoked)
    }

    pub async fn list_org_teams(&self) -> Result<Vec<OrgTeamItem>, sqlx::Error> {
        sqlx::query_as::<_, OrgTeamItem>(
            "SELECT t.id, t.name, t.is_active, \
                    coalesce(u_cnt.members, 0) AS member_count, \
                    coalesce(u_cnt.managers, 0) AS manager_count, \
                    coalesce(f_cnt.files, 0) AS file_count, \
                    t.created_at, t.updated_at \
             FROM teams t \
             LEFT JOIN ( \
                 SELECT team_id, \
                        count(*) FILTER (WHERE is_active) AS members, \
                        count(*) FILTER (WHERE is_active AND role = 'Manager') AS managers \
                 FROM users WHERE team_id IS NOT NULL GROUP BY team_id \
             ) u_cnt ON u_cnt.team_id = t.id \
             LEFT JOIN ( \
                 SELECT team_id, count(*) AS files \
                 FROM files WHERE team_id IS NOT NULL AND deleted_at IS NULL GROUP BY team_id \
             ) f_cnt ON f_cnt.team_id = t.id \
             ORDER BY t.is_active DESC, lower(t.name) ASC, t.id ASC",
        )
        .fetch_all(&self.pool)
        .await
    }

    pub async fn find_team_basic(&self, team_id: i64) -> Result<Option<(i64, String, bool)>, sqlx::Error> {
        sqlx::query_as::<_, (i64, String, bool)>(
            "SELECT id, name, is_active FROM teams WHERE id = $1",
        )
        .bind(team_id)
        .fetch_optional(&self.pool)
        .await
    }

    pub async fn team_name_exists_ci(
        &self,
        name: &str,
        exclude_id: Option<i64>,
    ) -> Result<bool, sqlx::Error> {
        match exclude_id {
            Some(eid) => {
                sqlx::query_scalar(
                    "SELECT EXISTS(SELECT 1 FROM teams WHERE lower(name) = lower($1) AND id <> $2)",
                )
                .bind(name)
                .bind(eid)
                .fetch_one(&self.pool)
                .await
            }
            None => {
                sqlx::query_scalar(
                    "SELECT EXISTS(SELECT 1 FROM teams WHERE lower(name) = lower($1))",
                )
                .bind(name)
                .fetch_one(&self.pool)
                .await
            }
        }
    }

    pub async fn count_active_team_members(&self, team_id: i64) -> Result<i64, sqlx::Error> {
        sqlx::query_scalar("SELECT count(*) FROM users WHERE team_id = $1 AND is_active")
            .bind(team_id)
            .fetch_one(&self.pool)
            .await
    }

    pub async fn create_team(&self, name: &str) -> Result<OrgTeamItem, sqlx::Error> {
        sqlx::query_as::<_, OrgTeamItem>(
            "INSERT INTO teams (name) VALUES ($1) \
             RETURNING id, name, is_active, \
                       0::bigint AS member_count, 0::bigint AS manager_count, 0::bigint AS file_count, \
                       created_at, updated_at",
        )
        .bind(name)
        .fetch_one(&self.pool)
        .await
    }

    pub async fn update_team(
        &self,
        team_id: i64,
        new_name: &str,
        new_active: bool,
    ) -> Result<OrgTeamItem, sqlx::Error> {
        let members: i64 = self.count_active_team_members(team_id).await.unwrap_or(0);
        let managers: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM users WHERE team_id = $1 AND is_active AND role = 'Manager'",
        )
        .bind(team_id)
        .fetch_one(&self.pool)
        .await
        .unwrap_or(0);
        let files: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM files WHERE team_id = $1 AND deleted_at IS NULL",
        )
        .bind(team_id)
        .fetch_one(&self.pool)
        .await
        .unwrap_or(0);

        sqlx::query_as::<_, OrgTeamItem>(
            "UPDATE teams SET name = $2, is_active = $3, updated_at = now() \
             WHERE id = $1 \
             RETURNING id, name, is_active, \
                       $4::bigint AS member_count, $5::bigint AS manager_count, $6::bigint AS file_count, \
                       created_at, updated_at",
        )
        .bind(team_id)
        .bind(new_name)
        .bind(new_active)
        .bind(members)
        .bind(managers)
        .bind(files)
        .fetch_one(&self.pool)
        .await
    }

    pub async fn list_team_members(&self, team_id: i64) -> Result<Vec<TeamMemberItem>, sqlx::Error> {
        sqlx::query_as::<_, TeamMemberItem>(
            "SELECT id, username, display_name, role, is_active \
             FROM users WHERE team_id = $1 \
             ORDER BY role, username",
        )
        .bind(team_id)
        .fetch_all(&self.pool)
        .await
    }

    pub async fn list_matrix_16(&self) -> Result<Vec<PermissionRow>, sqlx::Error> {
        sqlx::query_as::<_, PermissionRow>(
            "SELECT role, access_level, can_read, can_upload \
             FROM permissions \
             WHERE access_level <> 'private' \
             ORDER BY role, access_level",
        )
        .fetch_all(&self.pool)
        .await
    }

    pub async fn apply_permission_changes_with_audit(
        &self,
        diffs: &[PermissionCellDiff],
        audit_base: &AuditInput<'_>,
        reason_text: &str,
        log_file: &Path,
    ) -> Result<(), String> {
        let perm_pool = self
            .perm_pool
            .as_ref()
            .ok_or_else(|| "DB_PERM_USER/DB_PERM_PASS가 설정되지 않았습니다".to_string())?;

        let mut tx = perm_pool
            .begin()
            .await
            .map_err(|e| format!("tbox_perm transaction begin failed: {e}"))?;

        for diff in diffs {
            let res = sqlx::query(
                "UPDATE permissions SET can_read = $1, can_upload = $2 \
                 WHERE role = $3 AND access_level = $4",
            )
            .bind(diff.after_read)
            .bind(diff.after_upload)
            .bind(&diff.role)
            .bind(&diff.access_level)
            .execute(&mut *tx)
            .await
            .map_err(|e| format!("tbox_perm update failed: {e}"))?;

            if res.rows_affected() != 1 {
                let _ = tx.rollback().await;
                return Err("권한 칸을 바꾸지 못했습니다".to_string());
            }
        }

        // Write audit logs before committing perm transaction so un-audited changes cannot persist.
        for diff in diffs {
            let detail = serde_json::json!({
                "before": { "can_read": diff.before_read, "can_upload": diff.before_upload },
                "after": { "can_read": diff.after_read, "can_upload": diff.after_upload },
                "reason_text": reason_text,
                "otp_verified": true,
            });
            let entry = AuditInput {
                request_id: audit_base.request_id,
                actor_id: audit_base.actor_id,
                actor_name: audit_base.actor_name,
                actor_role: audit_base.actor_role,
                action: "permission.change",
                target_type: Some("system"),
                target_id: None,
                target_name: Some(&diff.key),
                access_level: None,
                result: "allow",
                reason: None,
                ip: audit_base.ip,
                user_agent: audit_base.user_agent,
                detail: Some(&detail),
                summary: "권한 매트릭스 변경",
            };
            if let Err(err) = self.insert_audit_log(&entry, log_file).await {
                let _ = tx.rollback().await;
                return Err(format!("audit insert failed during permission update: {err}"));
            }
        }

        tx.commit()
            .await
            .map_err(|e| format!("tbox_perm commit failed: {e}"))?;

        Ok(())
    }

    pub async fn list_all_shares(&self) -> Result<Vec<AdminShareRow>, sqlx::Error> {
        sqlx::query_as::<_, AdminShareRow>(
            "SELECT s.id, f.original_name AS file_name, u.username AS issued_by, \
                    s.expires_at, s.max_downloads, s.download_count, s.revoked_at, \
                    s.created_at, s.reason_text, (s.expires_at <= now()) AS is_expired \
             FROM share_links s \
             JOIN files f ON f.id = s.file_id \
             JOIN users u ON u.id = s.created_by \
             ORDER BY s.id DESC \
             LIMIT 200",
        )
        .fetch_all(&self.pool)
        .await
    }

    pub async fn query_audit_logs(
        &self,
        filters: &AuditQueryFilters,
        page: i64,
        per_page: i64,
    ) -> Result<(Vec<AuditItemOut>, i64), sqlx::Error> {
        let safe_page = page.max(1);
        let safe_limit = per_page.clamp(1, 50);
        let offset = (safe_page - 1) * safe_limit;

        let mut count_qb: QueryBuilder<Postgres> =
            QueryBuilder::new("SELECT count(*) FROM audit_logs WHERE TRUE");
        push_audit_filters(&mut count_qb, filters);
        let total: i64 = count_qb.build_query_scalar().fetch_one(&self.pool).await?;

        let mut list_qb: QueryBuilder<Postgres> = QueryBuilder::new(
            "SELECT id, happened_at, actor_name, actor_role, action, target_type, \
                    target_name, access_level, result, reason, host(ip) AS ip, user_agent, \
                    request_id::text AS request_id, detail, summary \
             FROM audit_logs WHERE TRUE",
        );
        push_audit_filters(&mut list_qb, filters);
        list_qb
            .push(" ORDER BY happened_at DESC, id DESC LIMIT ")
            .push_bind(safe_limit)
            .push(" OFFSET ")
            .push_bind(offset);

        let rows: Vec<AuditDbRow> = list_qb.build_query_as().fetch_all(&self.pool).await?;

        let out = rows
            .into_iter()
            .map(|mut r| {
                let anon_masked = r
                    .detail
                    .as_ref()
                    .and_then(|d| d.get("anon_board"))
                    .and_then(|v| v.as_bool())
                    == Some(true)
                    && !r.action.starts_with("report.")
                    && r.action != "anon.reveal";

                if anon_masked {
                    if let Some(orig) = r.actor_name.as_deref() {
                        if !orig.is_empty() {
                            r.summary = r.summary.replace(orig, "익명(익명게시판)");
                        }
                    }
                    r.actor_name = Some("익명(익명게시판)".to_string());
                    r.actor_role = None;
                    r.ip = None;
                    r.user_agent = None;
                    if let Some(serde_json::Value::Object(ref mut map)) = r.detail {
                        for k in ["login_ref", "actor_team", "token_id", "grant_id", "acting_as", "real_role"] {
                            map.remove(k);
                        }
                    }
                }

                let (origin, origin_hint) = classify_audit_origin(
                    r.actor_name.as_deref(),
                    r.user_agent.as_deref(),
                    &r.action,
                    Some(r.result.as_str()),
                    r.target_name.as_deref(),
                );

                AuditItemOut {
                    id: r.id,
                    happened_at: r.happened_at,
                    actor_name: r.actor_name,
                    actor_role: r.actor_role,
                    action: r.action,
                    target_type: r.target_type,
                    target_name: r.target_name,
                    access_level: r.access_level,
                    result: r.result,
                    reason: r.reason,
                    ip: r.ip,
                    user_agent: r.user_agent,
                    request_id: r.request_id,
                    detail: r.detail,
                    summary: r.summary,
                    origin,
                    origin_hint,
                }
            })
            .collect();

        Ok((out, total))
    }
}

fn push_audit_filters<'a>(qb: &mut QueryBuilder<'a, Postgres>, f: &'a AuditQueryFilters) {
    if let Some(ref login_ref) = f.login_ref {
        qb.push(" AND detail->>'login_ref' = ").push_bind(login_ref.as_str());
    } else if let Some(ref actor) = f.actor {
        qb.push(" AND actor_name = ").push_bind(actor.as_str());
    }
    if let Some(from) = f.from {
        qb.push(" AND happened_at >= ").push_bind(from);
    }
    if let Some(to) = f.to {
        qb.push(" AND happened_at <= ").push_bind(to);
    }
    if let Some(ref ip) = f.ip {
        qb.push(" AND ip = ").push_bind(ip.as_str()).push("::inet");
    }
    if f.actor.is_some() || f.login_ref.is_some() || f.ip.is_some() {
        qb.push(" AND NOT (coalesce(detail->>'anon_board', '') = 'true' AND action NOT LIKE 'report.%' AND action <> 'anon.reveal')");
    }
    if let Some(ref target) = f.target {
        let escaped = target
            .replace('#', "##")
            .replace('%', "#%")
            .replace('_', "#_");
        let pattern = format!("%{escaped}%");
        qb.push(" AND target_name ILIKE ").push_bind(pattern).push(" ESCAPE '#'");
    }
    if let Some(ref level) = f.level {
        qb.push(" AND access_level = ").push_bind(level.as_str());
    }
    if let Some(ref action) = f.action {
        qb.push(" AND action = ").push_bind(action.as_str());
    }
    if let Some(ref result) = f.result {
        qb.push(" AND result = ").push_bind(result.as_str());
    }
    if let Some(ref reason) = f.reason {
        qb.push(" AND reason = ").push_bind(reason.as_str());
    }
    if let Some(ref granted_by) = f.granted_by {
        qb.push(" AND detail->>'granted_by' = ").push_bind(granted_by.as_str());
    }
}

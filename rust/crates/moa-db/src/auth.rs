use chrono::{DateTime, Utc};
use moa_core::security::{LOCKOUT_MINUTES, MAX_FAILED_LOGINS};

use crate::models::{PermissionRow, UserRow};
use crate::Database;

#[derive(Debug, Clone)]
pub struct SessionUser {
    pub user: UserRow,
    pub real_role: String,
    pub real_team_id: Option<i64>,
    pub acting: bool,
    pub acting_as: Option<serde_json::Value>,
    pub origin: String,
    pub token_id: Option<i64>,
    pub session_id: String,
    pub session_expires_at: DateTime<Utc>,
    pub session_reauth_at: Option<DateTime<Utc>>,
    pub reauth_fresh: bool,
}

#[derive(Debug, sqlx::FromRow)]
struct SessionLookupRow {
    pub id: i64,
    pub username: String,
    pub password_hash: String,
    pub role: String,
    pub team_id: Option<i64>,
    pub is_active: bool,
    pub failed_count: i32,
    pub locked_until: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub expires_at: Option<DateTime<Utc>>,
    pub mfa_secret: Option<String>,
    pub mfa_enabled: bool,
    pub mfa_last_step: Option<i64>,
    pub updated_at: DateTime<Utc>,
    pub must_change_password: bool,
    pub mfa_setup_required: bool,
    pub mfa_recovery_required: bool,
    pub password_changed_at: Option<DateTime<Utc>>,
    pub temp_password_issued_at: Option<DateTime<Utc>>,
    pub display_name: Option<String>,
    pub high_contrast: bool,
    pub invited_account: bool,
    pub session_id: String,
    pub session_expires_at: DateTime<Utc>,
    pub session_reauth_at: Option<DateTime<Utc>>,
    pub reauth_fresh: bool,
    pub is_invalid: bool,
    pub act_role: Option<String>,
    pub act_team_id: Option<i64>,
    pub act_started_at: Option<DateTime<Utc>>,
    pub act_role_ok: bool,
    pub act_fresh: bool,
    pub origin: String,
    pub token_id: Option<i64>,
}

impl Database {
    pub async fn find_user_by_username(&self, username: &str) -> Result<Option<UserRow>, sqlx::Error> {
        sqlx::query_as::<_, UserRow>(
            "SELECT id, username, password_hash, role, team_id, is_active, failed_count, \
                    locked_until, created_at, expires_at, mfa_secret, mfa_enabled, mfa_last_step, \
                    updated_at, must_change_password, mfa_setup_required, mfa_recovery_required, \
                    password_changed_at, temp_password_issued_at, display_name, high_contrast, \
                    invited_account \
             FROM users WHERE username = $1",
        )
        .bind(username)
        .fetch_optional(&self.pool)
        .await
    }

    pub async fn find_user_by_id(&self, user_id: i64) -> Result<Option<UserRow>, sqlx::Error> {
        sqlx::query_as::<_, UserRow>(
            "SELECT id, username, password_hash, role, team_id, is_active, failed_count, \
                    locked_until, created_at, expires_at, mfa_secret, mfa_enabled, mfa_last_step, \
                    updated_at, must_change_password, mfa_setup_required, mfa_recovery_required, \
                    password_changed_at, temp_password_issued_at, display_name, high_contrast, \
                    invited_account \
             FROM users WHERE id = $1",
        )
        .bind(user_id)
        .fetch_optional(&self.pool)
        .await
    }

    pub async fn lookup_valid_session(
        &self,
        session_hash: &str,
        idle_min: i64,
        client_ip: Option<&str>,
        touch: bool,
    ) -> Result<Option<SessionUser>, sqlx::Error> {
        let row = sqlx::query_as::<_, SessionLookupRow>(
            "SELECT u.id, u.username, u.password_hash, u.role, u.team_id, u.is_active, \
                    u.failed_count, u.locked_until, u.created_at, u.expires_at, u.mfa_secret, \
                    u.mfa_enabled, u.mfa_last_step, u.updated_at, u.must_change_password, \
                    u.mfa_setup_required, u.mfa_recovery_required, u.password_changed_at, \
                    u.temp_password_issued_at, u.display_name, u.high_contrast, u.invited_account, \
                    s.id AS session_id, s.expires_at AS session_expires_at, \
                    s.reauth_at AS session_reauth_at, \
                    (s.reauth_at IS NOT NULL \
                     AND s.reauth_at > now() - make_interval(mins => $3::int)) AS reauth_fresh, \
                    (s.expires_at <= now() \
                     OR s.last_seen_at + make_interval(mins => CASE \
                         WHEN s.origin = 'token' THEN $5::int \
                         WHEN u.role = 'Guest' THEN LEAST($2::int, $6::int) \
                         ELSE $2::int \
                     END) <= now() \
                     OR NOT u.is_active \
                     OR (u.expires_at IS NOT NULL AND u.expires_at <= now()) \
                     OR (s.origin = 'token' AND (tok.id IS NULL OR tok.revoked_at IS NOT NULL OR tok.expires_at <= now() \
                         OR (tok.bound_ip IS NOT NULL AND NOT COALESCE(tok.bound_ip = $4::inet, false))))) AS is_invalid, \
                    s.act_role, s.act_team_id, s.act_started_at, \
                    (u.role = 'Admin') AS act_role_ok, \
                    (s.act_last_seen_at IS NOT NULL AND s.act_last_seen_at >= now() - interval '30 minutes') AS act_fresh, \
                    s.origin, s.token_id \
             FROM sessions s \
             JOIN users u ON u.id = s.user_id \
             LEFT JOIN api_tokens tok ON tok.id = s.token_id \
             WHERE s.id = $1",
        )
        .bind(session_hash)
        .bind(idle_min as i32)
        .bind(moa_core::security::REAUTH_MINUTES as i32)
        .bind(client_ip)
        .bind(moa_core::security::TOKEN_SESSION_IDLE_MIN as i32)
        .bind(moa_core::security::GUEST_SESSION_IDLE_MIN as i32)
        .fetch_optional(&self.pool)
        .await?;

        let Some(row) = row else {
            return Ok(None);
        };

        if row.is_invalid {
            let _ = self.delete_session(session_hash).await;
            return Ok(None);
        }

        let act_valid = row.act_role.is_some() && row.act_role_ok && row.act_fresh;

        if touch {
            sqlx::query(
                "UPDATE sessions \
                 SET last_seen_at = now(), \
                     act_last_seen_at = CASE WHEN $2 THEN now() ELSE act_last_seen_at END \
                 WHERE id = $1",
            )
            .bind(&row.session_id)
            .bind(act_valid)
            .execute(&self.pool)
            .await?;
        }

        let real_role = row.role.clone();
        let real_team_id = row.team_id;
        let acting_as = if act_valid {
            Some(serde_json::json!({
                "role": row.act_role.as_deref(),
                "team_id": row.act_team_id,
                "since": row.act_started_at,
            }))
        } else {
            None
        };

        let effective_role = if act_valid {
            row.act_role.unwrap_or_else(|| real_role.clone())
        } else {
            real_role.clone()
        };
        let effective_team_id = if act_valid { row.act_team_id } else { real_team_id };

        let user = UserRow {
            id: row.id,
            username: row.username,
            password_hash: row.password_hash,
            role: effective_role,
            team_id: effective_team_id,
            is_active: row.is_active,
            failed_count: row.failed_count,
            locked_until: row.locked_until,
            created_at: row.created_at,
            expires_at: row.expires_at,
            mfa_secret: row.mfa_secret,
            mfa_enabled: row.mfa_enabled,
            mfa_last_step: row.mfa_last_step,
            updated_at: row.updated_at,
            must_change_password: row.must_change_password,
            mfa_setup_required: row.mfa_setup_required,
            mfa_recovery_required: row.mfa_recovery_required,
            password_changed_at: row.password_changed_at,
            temp_password_issued_at: row.temp_password_issued_at,
            display_name: row.display_name,
            high_contrast: row.high_contrast,
            invited_account: row.invited_account,
        };

        Ok(Some(SessionUser {
            user,
            real_role,
            real_team_id,
            acting: act_valid,
            acting_as,
            origin: row.origin,
            token_id: row.token_id,
            session_id: row.session_id,
            session_expires_at: row.session_expires_at,
            session_reauth_at: row.session_reauth_at,
            reauth_fresh: row.reauth_fresh,
        }))
    }

    async fn prune_excess_user_sessions(
        tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
        user_id: i64,
    ) -> Result<(), sqlx::Error> {
        sqlx::query("DELETE FROM sessions WHERE expires_at <= now()")
            .execute(&mut **tx)
            .await?;
        let keep_before_insert = (moa_core::security::MAX_SESSIONS_PER_USER - 1).max(0);
        sqlx::query(
            "DELETE FROM sessions \
             WHERE user_id = $1 \
               AND id NOT IN ( \
                   SELECT id FROM sessions \
                   WHERE user_id = $1 \
                   ORDER BY last_seen_at DESC, created_at DESC, id DESC \
                   LIMIT $2 \
               )",
        )
        .bind(user_id)
        .bind(keep_before_insert)
        .execute(&mut **tx)
        .await?;
        Ok(())
    }

    pub async fn create_session(
        &self,
        session_hash: &str,
        user_id: i64,
        max_hours: i64,
        ip: Option<&str>,
        ua: Option<&str>,
    ) -> Result<(), sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        Self::prune_excess_user_sessions(&mut tx, user_id).await?;
        sqlx::query(
            "INSERT INTO sessions (id, user_id, expires_at, ip, user_agent) \
             VALUES ($1, $2, now() + make_interval(hours => $3::int), $4::inet, $5)",
        )
        .bind(session_hash)
        .bind(user_id)
        .bind(max_hours as i32)
        .bind(ip)
        .bind(ua)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn delete_session(&self, session_hash: &str) -> Result<(), sqlx::Error> {
        sqlx::query("DELETE FROM sessions WHERE id = $1")
            .bind(session_hash)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn delete_user_sessions(&self, user_id: i64) -> Result<(), sqlx::Error> {
        sqlx::query("DELETE FROM sessions WHERE user_id = $1")
            .bind(user_id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn delete_other_user_sessions(
        &self,
        user_id: i64,
        keep_session_hash: &str,
    ) -> Result<u64, sqlx::Error> {
        let res = sqlx::query("DELETE FROM sessions WHERE user_id = $1 AND id <> $2")
            .bind(user_id)
            .bind(keep_session_hash)
            .execute(&self.pool)
            .await?;
        Ok(res.rows_affected())
    }

    pub async fn set_session_reauth(
        &self,
        session_hash: &str,
        user_id: i64,
        reauth_minutes: i64,
    ) -> Result<DateTime<Utc>, sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        let reauth_until: DateTime<Utc> = sqlx::query_scalar(
            "UPDATE sessions \
             SET reauth_at = now() \
             WHERE id = $1 \
             RETURNING reauth_at + make_interval(mins => $2::int)",
        )
        .bind(session_hash)
        .bind(reauth_minutes as i32)
        .fetch_one(&mut *tx)
        .await?;

        sqlx::query("UPDATE users SET failed_count = 0, locked_until = NULL WHERE id = $1")
            .bind(user_id)
            .execute(&mut *tx)
            .await?;

        tx.commit().await?;
        Ok(reauth_until)
    }

    pub async fn mark_mfa_step(&self, user_id: i64, step: i64) -> Result<(), sqlx::Error> {
        sqlx::query("UPDATE users SET mfa_last_step = $2, updated_at = now() WHERE id = $1")
            .bind(user_id)
            .bind(step)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn try_advance_mfa_step(&self, user_id: i64, step: i64) -> Result<bool, sqlx::Error> {
        let res = sqlx::query(
            "UPDATE users \
             SET mfa_last_step = $2, updated_at = now() \
             WHERE id = $1 AND (mfa_last_step IS NULL OR mfa_last_step < $2)",
        )
        .bind(user_id)
        .bind(step)
        .execute(&self.pool)
        .await?;
        Ok(res.rows_affected() > 0)
    }

    pub async fn record_failed_login(&self, user_id: i64) -> Result<i32, sqlx::Error> {
        let count: i32 = sqlx::query_scalar(
            "UPDATE users \
             SET failed_count = failed_count + 1, \
                 locked_until = CASE \
                     WHEN failed_count + 1 >= $2 THEN now() + make_interval(mins => $3::int) \
                     ELSE locked_until \
                 END \
             WHERE id = $1 \
             RETURNING failed_count",
        )
        .bind(user_id)
        .bind(MAX_FAILED_LOGINS)
        .bind(LOCKOUT_MINUTES as i32)
        .fetch_one(&self.pool)
        .await?;

        if count >= MAX_FAILED_LOGINS {
            let _ = self.delete_user_sessions(user_id).await;
        }
        Ok(count)
    }

    pub async fn record_login_success(
        &self,
        user_id: i64,
        mfa_step: Option<i64>,
    ) -> Result<(), sqlx::Error> {
        if let Some(step) = mfa_step {
            sqlx::query(
                "UPDATE users \
                 SET failed_count = 0, locked_until = NULL, mfa_last_step = $2 \
                 WHERE id = $1",
            )
            .bind(user_id)
            .bind(step)
            .execute(&self.pool)
            .await?;
        } else {
            sqlx::query(
                "UPDATE users \
                 SET failed_count = 0, locked_until = NULL \
                 WHERE id = $1",
            )
            .bind(user_id)
            .execute(&self.pool)
            .await?;
        }
        Ok(())
    }

    /// Updates password hash, clears forced password rotation, and revokes active tokens/passkeys.
    pub async fn update_password(
        &self,
        user_id: i64,
        new_hash: &str,
    ) -> Result<(u64, u64), sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        sqlx::query(
            "UPDATE users \
             SET password_hash = $2, \
                 must_change_password = false, \
                 password_changed_at = now(), \
                 temp_password_issued_at = NULL, \
                 updated_at = now() \
             WHERE id = $1",
        )
        .bind(user_id)
        .bind(new_hash)
        .execute(&mut *tx)
        .await?;
        let tok_res = sqlx::query(
            "UPDATE api_tokens \
             SET revoked_at = now() \
             WHERE user_id = $1 AND revoked_at IS NULL",
        )
        .bind(user_id)
        .execute(&mut *tx)
        .await?;
        let pk_res = sqlx::query(
            "UPDATE passkeys \
             SET revoked_at = now(), revoked_by = $1, revoke_reason = 'password_change' \
             WHERE user_id = $1 AND revoked_at IS NULL",
        )
        .bind(user_id)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok((tok_res.rows_affected(), pk_res.rows_affected()))
    }

    pub async fn set_mfa_secret_pending(&self, user_id: i64, secret: &str) -> Result<(), sqlx::Error> {
        sqlx::query(
            "UPDATE users \
             SET mfa_secret = $2, updated_at = now() \
             WHERE id = $1 AND mfa_enabled = false",
        )
        .bind(user_id)
        .bind(secret)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn enable_mfa(&self, user_id: i64, step: i64) -> Result<(), sqlx::Error> {
        sqlx::query(
            "UPDATE users \
             SET mfa_enabled = true, \
                 mfa_setup_required = false, \
                 mfa_recovery_required = false, \
                 mfa_last_step = GREATEST(COALESCE(mfa_last_step, 0), $2), \
                 updated_at = now() \
             WHERE id = $1 AND mfa_secret IS NOT NULL",
        )
        .bind(user_id)
        .bind(step)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Disables TOTP MFA so the user can rotate authenticator devices without revoking passkeys.
    pub async fn disable_mfa(&self, user_id: i64) -> Result<(), sqlx::Error> {
        sqlx::query(
            "UPDATE users \
             SET mfa_enabled = false, \
                 mfa_secret = NULL, \
                 mfa_setup_required = true, \
                 mfa_last_step = NULL, \
                 updated_at = now() \
             WHERE id = $1",
        )
        .bind(user_id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn update_high_contrast(&self, user_id: i64, enabled: bool) -> Result<(), sqlx::Error> {
        sqlx::query("UPDATE users SET high_contrast = $2, updated_at = now() WHERE id = $1")
            .bind(user_id)
            .bind(enabled)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn list_permissions(&self, role: &str) -> Result<Vec<PermissionRow>, sqlx::Error> {
        sqlx::query_as::<_, PermissionRow>(
            "SELECT role, access_level, can_read, can_upload \
             FROM permissions WHERE role = $1 ORDER BY access_level",
        )
        .bind(role)
        .fetch_all(&self.pool)
        .await
    }

    pub async fn count_visible_files_summary(&self) -> Result<(i64, i64), sqlx::Error> {
        let files_count: i64 =
            sqlx::query_scalar("SELECT count(*) FROM files WHERE deleted_at IS NULL")
                .fetch_one(&self.pool)
                .await
                .unwrap_or(0);
        let folders_count: i64 = sqlx::query_scalar("SELECT count(*) FROM folders")
            .fetch_one(&self.pool)
            .await
            .unwrap_or(0);
        Ok((files_count, folders_count))
    }

    /// Creates an initial Admin account if the username does not exist yet.
    /// Returns `(user_id, created)` without altering an existing user's credentials.
    pub async fn ensure_admin_user(
        &self,
        username: &str,
        display_name: &str,
        password_hash: &str,
    ) -> Result<(i64, bool), sqlx::Error> {
        if let Some(existing_id) =
            sqlx::query_scalar::<_, i64>("SELECT id FROM users WHERE username = $1")
                .bind(username)
                .fetch_optional(&self.pool)
                .await?
        {
            return Ok((existing_id, false));
        }

        let created_id: i64 = sqlx::query_scalar(
            "INSERT INTO users (username, display_name, password_hash, role, team_id, is_active, must_change_password, mfa_setup_required) \
             VALUES ($1, $2, $3, 'Admin', NULL, true, false, false) \
             RETURNING id",
        )
        .bind(username)
        .bind(display_name)
        .bind(password_hash)
        .fetch_one(&self.pool)
        .await?;

        Ok((created_id, true))
    }

    pub async fn get_team_name(&self, team_id: i64) -> Result<Option<String>, sqlx::Error> {
        sqlx::query_scalar("SELECT name FROM teams WHERE id = $1")
            .bind(team_id)
            .fetch_optional(&self.pool)
            .await
    }

    pub async fn count_active_passkeys(&self, user_id: i64) -> Result<i64, sqlx::Error> {
        sqlx::query_scalar(
            "SELECT count(*) FROM passkeys \
             WHERE user_id = $1 \
               AND revoked_at IS NULL \
               AND COALESCE(last_used_at, created_at) >= now() - interval '90 days'",
        )
        .bind(user_id)
        .fetch_one(&self.pool)
        .await
    }

    pub async fn count_pending_access_requests(&self, owner_id: i64) -> Result<i64, sqlx::Error> {
        sqlx::query_scalar(
            "SELECT count(*) \
             FROM access_requests r \
             LEFT JOIN files f ON f.id = r.file_id \
             LEFT JOIN folders d ON d.id = r.folder_id \
             WHERE r.status = 'pending' \
               AND ( \
                   (f.id IS NOT NULL AND f.uploaded_by = $1 AND f.deleted_at IS NULL AND f.purged_at IS NULL AND f.access_level = 'private') \
                   OR (d.id IS NOT NULL AND d.created_by = $1 AND d.access_level = 'private') \
               )",
        )
        .bind(owner_id)
        .fetch_one(&self.pool)
        .await
    }

    pub async fn list_active_fetch_hosts(&self) -> Result<Vec<(String, Option<String>)>, sqlx::Error> {
        sqlx::query_as::<_, (String, Option<String>)>(
            "SELECT host, note FROM fetch_hosts WHERE is_active = true ORDER BY host ASC",
        )
        .fetch_all(&self.pool)
        .await
    }

    pub async fn set_acting_as(
        &self,
        session_hash: &str,
        role: &str,
        team_id: Option<i64>,
    ) -> Result<(), sqlx::Error> {
        sqlx::query(
            "UPDATE sessions \
             SET act_role = $2, act_team_id = $3, \
                 act_started_at = now(), act_last_seen_at = now() \
             WHERE id = $1",
        )
        .bind(session_hash)
        .bind(role)
        .bind(team_id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn clear_acting_as(&self, session_hash: &str) -> Result<(), sqlx::Error> {
        sqlx::query(
            "UPDATE sessions \
             SET act_role = NULL, act_team_id = NULL, \
                 act_started_at = NULL, act_last_seen_at = NULL \
             WHERE id = $1",
        )
        .bind(session_hash)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn count_recent_session_links(&self, token_id: i64) -> Result<i64, sqlx::Error> {
        let issued: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM session_links \
             WHERE token_id = $1 AND created_at > now() - interval '60 seconds'",
        )
        .bind(token_id)
        .fetch_one(&self.pool)
        .await?;
        let denied: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM audit_logs \
             WHERE action = 'session.link' AND result = 'deny' AND reason = 'ip_mismatch' \
               AND detail->>'token_id' = $1::text \
               AND happened_at > now() - interval '60 seconds'",
        )
        .bind(token_id)
        .fetch_one(&self.pool)
        .await?;
        Ok(issued + denied)
    }

    pub async fn create_session_link(
        &self,
        code_hash: &str,
        token_id: i64,
        user_id: i64,
        ip: &str,
        ttl_secs: i32,
    ) -> Result<DateTime<Utc>, sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        let expires_at: DateTime<Utc> = sqlx::query_scalar(
            "INSERT INTO session_links (code_hash, token_id, user_id, ip, expires_at) \
             VALUES ($1, $2, $3, $4::inet, now() + make_interval(secs => $5)) \
             RETURNING expires_at",
        )
        .bind(code_hash)
        .bind(token_id)
        .bind(user_id)
        .bind(ip)
        .bind(ttl_secs)
        .fetch_one(&mut *tx)
        .await?;
        sqlx::query("DELETE FROM session_links WHERE expires_at < now() - interval '1 day'")
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(expires_at)
    }

    pub async fn find_session_link_by_hash(
        &self,
        code_hash: &str,
        cur_ip: Option<&str>,
    ) -> Result<Option<SessionLinkLookup>, sqlx::Error> {
        sqlx::query_as::<_, SessionLinkLookup>(
            "SELECT l.id, l.token_id, l.user_id, u.username, u.role, \
                    (l.used_at IS NOT NULL) AS is_used, \
                    (l.expires_at <= now()) AS is_expired, \
                    (t.revoked_at IS NULL AND t.expires_at > now() \
                     AND ('session.open' = ANY(string_to_array(t.scope, '+')) \
                          OR 'session.open' = ANY(string_to_array(t.scope, ' '))) \
                     AND t.bound_ip = l.ip) AS token_ok, \
                    COALESCE(l.ip = $2::inet, false) AS ip_ok, \
                    u.is_active, \
                    (u.expires_at IS NOT NULL AND u.expires_at <= now()) AS user_expired, \
                    u.must_change_password, u.mfa_enabled, u.mfa_recovery_required, \
                    host(l.ip)::text AS link_ip \
             FROM session_links l \
             JOIN api_tokens t ON t.id = l.token_id \
             JOIN users u ON u.id = l.user_id \
             WHERE l.code_hash = $1",
        )
        .bind(code_hash)
        .bind(cur_ip)
        .fetch_optional(&self.pool)
        .await
    }

    pub async fn consume_session_link_and_create_session(
        &self,
        link_id: i64,
        user_id: i64,
        token_id: i64,
        session_hash: &str,
        max_hours: i64,
        ip: Option<&str>,
        ua: Option<&str>,
    ) -> Result<bool, sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        let consumed: Option<i64> = sqlx::query_scalar(
            "UPDATE session_links \
             SET used_at = now() \
             WHERE id = $1 AND used_at IS NULL AND expires_at > now() \
             RETURNING id",
        )
        .bind(link_id)
        .fetch_optional(&mut *tx)
        .await?;
        if consumed.is_none() {
            tx.rollback().await?;
            return Ok(false);
        }

        Self::prune_excess_user_sessions(&mut tx, user_id).await?;
        sqlx::query(
            "INSERT INTO sessions (id, user_id, expires_at, ip, user_agent, origin, token_id) \
             VALUES ($1, $2, now() + make_interval(hours => $3::int), $4::inet, $5, 'token', $6)",
        )
        .bind(session_hash)
        .bind(user_id)
        .bind(max_hours as i32)
        .bind(ip)
        .bind(ua)
        .bind(token_id)
        .execute(&mut *tx)
        .await?;

        tx.commit().await?;
        Ok(true)
    }
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct SessionLinkLookup {
    pub id: i64,
    pub token_id: i64,
    pub user_id: i64,
    pub username: String,
    pub role: String,
    pub is_used: bool,
    pub is_expired: bool,
    pub token_ok: bool,
    pub ip_ok: bool,
    pub is_active: bool,
    pub user_expired: bool,
    pub must_change_password: bool,
    pub mfa_enabled: bool,
    pub mfa_recovery_required: bool,
    pub link_ip: Option<String>,
}

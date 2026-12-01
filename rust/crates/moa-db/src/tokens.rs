use chrono::{DateTime, Utc};

use crate::models::UserRow;
use crate::{is_unique_violation, Database};

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct ApiTokenLookupRow {
    pub id: i64,
    pub user_id: i64,
    pub scope: String,
    pub is_expired: bool,
    pub ip_ok: bool,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct ApiTokenListRow {
    pub id: i64,
    pub name: String,
    pub hint: String,
    pub reason_text: Option<String>,
    pub scope: String,
    pub created_at: DateTime<Utc>,
    pub last_used_at: Option<DateTime<Utc>>,
    pub revoked_at: Option<DateTime<Utc>>,
    pub expires_at: DateTime<Utc>,
    pub bound_ip: Option<String>,
    pub expires_soon: bool,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct UserAuthRow {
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
    pub is_expired: bool,
}

impl From<UserAuthRow> for UserRow {
    fn from(r: UserAuthRow) -> Self {
        Self {
            id: r.id,
            username: r.username,
            password_hash: r.password_hash,
            role: r.role,
            team_id: r.team_id,
            is_active: r.is_active,
            failed_count: r.failed_count,
            locked_until: r.locked_until,
            created_at: r.created_at,
            expires_at: r.expires_at,
            mfa_secret: r.mfa_secret,
            mfa_enabled: r.mfa_enabled,
            mfa_last_step: r.mfa_last_step,
            updated_at: r.updated_at,
            must_change_password: r.must_change_password,
            mfa_setup_required: r.mfa_setup_required,
            mfa_recovery_required: r.mfa_recovery_required,
            password_changed_at: r.password_changed_at,
            temp_password_issued_at: r.temp_password_issued_at,
            display_name: r.display_name,
            high_contrast: r.high_contrast,
            invited_account: r.invited_account,
        }
    }
}

#[derive(Debug)]
pub enum IssueTokenError {
    LimitExceeded,
    OneSessionOpenConflict,
    Db(sqlx::Error),
}

#[derive(Debug, Clone)]
pub struct IssuedTokenResult {
    pub id: i64,
    pub expires_at: DateTime<Utc>,
    pub replaced: Vec<(i64, String)>,
}

impl Database {
    pub async fn lookup_api_token(
        &self,
        token_hash: &str,
        client_ip: Option<&str>,
    ) -> Result<Option<ApiTokenLookupRow>, sqlx::Error> {
        sqlx::query_as::<_, ApiTokenLookupRow>(
            "SELECT id, user_id, scope, \
                    (expires_at <= now()) AS is_expired, \
                    (bound_ip IS NULL OR COALESCE(bound_ip = $2::inet, false)) AS ip_ok \
             FROM api_tokens \
             WHERE token_hash = $1 AND revoked_at IS NULL",
        )
        .bind(token_hash)
        .bind(client_ip)
        .fetch_optional(&self.pool)
        .await
    }

    pub async fn touch_api_token(&self, token_id: i64) -> Result<(), sqlx::Error> {
        sqlx::query(
            "UPDATE api_tokens \
             SET last_used_at = now() \
             WHERE id = $1 \
               AND (last_used_at IS NULL OR last_used_at < now() - interval '60 seconds')",
        )
        .bind(token_id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn find_user_auth_by_id(
        &self,
        user_id: i64,
    ) -> Result<Option<UserAuthRow>, sqlx::Error> {
        sqlx::query_as::<_, UserAuthRow>(
            "SELECT id, username, password_hash, role, team_id, is_active, failed_count, \
                    locked_until, created_at, expires_at, mfa_secret, mfa_enabled, mfa_last_step, \
                    updated_at, must_change_password, mfa_setup_required, mfa_recovery_required, \
                    password_changed_at, temp_password_issued_at, display_name, high_contrast, \
                    invited_account, \
                    (expires_at IS NOT NULL AND expires_at <= now()) AS is_expired \
             FROM users WHERE id = $1",
        )
        .bind(user_id)
        .fetch_optional(&self.pool)
        .await
    }

    pub async fn find_user_auth_by_username(
        &self,
        username: &str,
    ) -> Result<Option<UserAuthRow>, sqlx::Error> {
        sqlx::query_as::<_, UserAuthRow>(
            "SELECT id, username, password_hash, role, team_id, is_active, failed_count, \
                    locked_until, created_at, expires_at, mfa_secret, mfa_enabled, mfa_last_step, \
                    updated_at, must_change_password, mfa_setup_required, mfa_recovery_required, \
                    password_changed_at, temp_password_issued_at, display_name, high_contrast, \
                    invited_account, \
                    (expires_at IS NOT NULL AND expires_at <= now()) AS is_expired \
             FROM users WHERE username = $1",
        )
        .bind(username)
        .fetch_optional(&self.pool)
        .await
    }

    pub async fn list_user_api_tokens(
        &self,
        user_id: i64,
    ) -> Result<Vec<ApiTokenListRow>, sqlx::Error> {
        sqlx::query_as::<_, ApiTokenListRow>(
            "SELECT id, name, hint, reason_text, scope, \
                    created_at, last_used_at, revoked_at, expires_at, \
                    host(bound_ip) AS bound_ip, \
                    (expires_at < now() + interval '14 days') AS expires_soon \
             FROM api_tokens \
             WHERE user_id = $1 \
             ORDER BY id ASC",
        )
        .bind(user_id)
        .fetch_all(&self.pool)
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn issue_personal_api_token(
        &self,
        user_id: i64,
        name: &str,
        token_hash: &str,
        hint: &str,
        purpose: &str,
        scope: &str,
        ttl_days: i32,
        bound_ip: Option<&str>,
        replace_session_open: bool,
    ) -> Result<IssuedTokenResult, IssueTokenError> {
        for attempt in 0..2 {
            let mut tx = self.pool.begin().await.map_err(IssueTokenError::Db)?;

            let replaced: Vec<(i64, String)> = if replace_session_open {
                sqlx::query_as::<_, (i64, String)>(
                    "UPDATE api_tokens \
                     SET revoked_at = now(), revoked_by = $1 \
                     WHERE user_id = $2 \
                       AND 'session.open' = ANY (string_to_array(scope, '+')) \
                       AND revoked_at IS NULL \
                     RETURNING id, name",
                )
                .bind(user_id)
                .bind(user_id)
                .fetch_all(&mut *tx)
                .await
                .map_err(IssueTokenError::Db)?
            } else {
                Vec::new()
            };

            let live_count: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM api_tokens WHERE user_id = $1 AND revoked_at IS NULL",
            )
            .bind(user_id)
            .fetch_one(&mut *tx)
            .await
            .map_err(IssueTokenError::Db)?;

            if live_count >= 5 {
                let _ = tx.rollback().await;
                return Err(IssueTokenError::LimitExceeded);
            }

            let res = sqlx::query_as::<_, (i64, DateTime<Utc>)>(
                "INSERT INTO api_tokens (user_id, name, token_hash, hint, created_by, reason_text, scope, expires_at, bound_ip) \
                 VALUES ($1, $2, $3, $4, $5, $6, $7, now() + make_interval(days => $8::int), $9::inet) \
                 RETURNING id, expires_at",
            )
            .bind(user_id)
            .bind(name)
            .bind(token_hash)
            .bind(hint)
            .bind(user_id)
            .bind(purpose)
            .bind(scope)
            .bind(ttl_days)
            .bind(bound_ip)
            .fetch_one(&mut *tx)
            .await;

            match res {
                Ok((id, expires_at)) => {
                    tx.commit().await.map_err(IssueTokenError::Db)?;
                    return Ok(IssuedTokenResult {
                        id,
                        expires_at,
                        replaced,
                    });
                }
                Err(e) if replace_session_open && is_unique_violation(&e) => {
                    let _ = tx.rollback().await;
                    if attempt == 0 {
                        continue;
                    }
                    return Err(IssueTokenError::OneSessionOpenConflict);
                }
                Err(e) => {
                    let _ = tx.rollback().await;
                    return Err(IssueTokenError::Db(e));
                }
            }
        }

        Err(IssueTokenError::OneSessionOpenConflict)
    }

    pub async fn find_user_api_token_basic(
        &self,
        token_id: i64,
        user_id: i64,
    ) -> Result<Option<(i64, String, Option<DateTime<Utc>>)>, sqlx::Error> {
        sqlx::query_as::<_, (i64, String, Option<DateTime<Utc>>)>(
            "SELECT id, name, revoked_at FROM api_tokens WHERE id = $1 AND user_id = $2",
        )
        .bind(token_id)
        .bind(user_id)
        .fetch_optional(&self.pool)
        .await
    }

    pub async fn revoke_api_token(
        &self,
        token_id: i64,
        user_id: i64,
        revoked_by: i64,
    ) -> Result<bool, sqlx::Error> {
        let res = sqlx::query(
            "UPDATE api_tokens \
             SET revoked_at = now(), revoked_by = $1 \
             WHERE id = $2 AND user_id = $3 AND revoked_at IS NULL",
        )
        .bind(revoked_by)
        .bind(token_id)
        .bind(user_id)
        .execute(&self.pool)
        .await?;
        Ok(res.rows_affected() == 1)
    }
}

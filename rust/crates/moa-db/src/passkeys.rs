use chrono::{DateTime, Utc};
use serde::Serialize;
use uuid::Uuid;

use crate::Database;

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct PasskeySummaryRow {
    pub id: i64,
    pub name: String,
    pub device_hint: String,
    pub transports: Vec<String>,
    pub backup_eligible: bool,
    pub backed_up: bool,
    pub created_at: DateTime<Utc>,
    pub last_used_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct PasskeyAuthRow {
    pub id: i64,
    pub user_id: i64,
    pub credential_id: Vec<u8>,
    pub public_key: Vec<u8>,
    pub sign_count: i64,
    pub user_handle: Vec<u8>,
    pub transports: Vec<String>,
    pub username: String,
    pub role: String,
    pub is_active: bool,
    pub locked_until: Option<DateTime<Utc>>,
    pub expires_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone)]
pub struct NewPasskey<'a> {
    pub user_id: i64,
    pub credential_id: &'a [u8],
    pub public_key: &'a [u8],
    pub sign_count: i64,
    pub user_handle: &'a [u8],
    pub backup_eligible: bool,
    pub backed_up: bool,
    pub transports: &'a [String],
    pub aaguid: Option<Uuid>,
    pub name: &'a str,
    pub device_hint: &'a str,
}

impl Database {
    pub async fn passkey_tables_ready(&self) -> bool {
        sqlx::query_scalar::<_, bool>(
            "SELECT (to_regclass('public.passkeys') IS NOT NULL
                     AND to_regclass('public.passkey_challenges') IS NOT NULL)",
        )
        .fetch_one(self.pool())
        .await
        .unwrap_or(false)
    }

    pub async fn purge_expired_passkey_challenges(&self) -> Result<(), sqlx::Error> {
        sqlx::query(
            "DELETE FROM passkey_challenges WHERE expires_at < now() - interval '10 minutes'",
        )
        .execute(self.pool())
        .await?;
        Ok(())
    }

    pub async fn passkey_login_busy(&self, max_live: i64) -> Result<bool, sqlx::Error> {
        let count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*)
             FROM passkey_challenges
             WHERE purpose = 'login' AND used_at IS NULL AND expires_at > now()",
        )
        .fetch_one(self.pool())
        .await?;
        Ok(count >= max_live)
    }

    pub async fn issue_passkey_challenge(
        &self,
        challenge_hash: &str,
        purpose: &str,
        user_id: Option<i64>,
        session_id: Option<&str>,
        binding_hash: Option<&str>,
        ttl_secs: i32,
    ) -> Result<(), sqlx::Error> {
        sqlx::query(
            "INSERT INTO passkey_challenges
                (challenge_hash, purpose, user_id, session_id, binding_hash, expires_at)
             VALUES
                ($1, $2, $3, $4, $5, now() + make_interval(secs => $6))",
        )
        .bind(challenge_hash)
        .bind(purpose)
        .bind(user_id)
        .bind(session_id)
        .bind(binding_hash)
        .bind(ttl_secs)
        .execute(self.pool())
        .await?;
        Ok(())
    }

    pub async fn consume_passkey_login_challenge(
        &self,
        challenge_hash: &str,
        binding_hash: &str,
    ) -> Result<bool, sqlx::Error> {
        let hit: Option<i64> = sqlx::query_scalar(
            "UPDATE passkey_challenges
             SET used_at = now()
             WHERE challenge_hash = $1
               AND purpose = 'login'
               AND used_at IS NULL
               AND expires_at > now()
               AND binding_hash = $2
             RETURNING id",
        )
        .bind(challenge_hash)
        .bind(binding_hash)
        .fetch_optional(self.pool())
        .await?;
        Ok(hit.is_some())
    }

    pub async fn consume_passkey_session_challenge(
        &self,
        challenge_hash: &str,
        purpose: &str,
        user_id: i64,
        session_id: &str,
    ) -> Result<bool, sqlx::Error> {
        if !matches!(purpose, "register" | "reauth") || session_id.is_empty() {
            return Ok(false);
        }
        let hit: Option<i64> = sqlx::query_scalar(
            "UPDATE passkey_challenges
             SET used_at = now()
             WHERE challenge_hash = $1
               AND purpose = $2
               AND used_at IS NULL
               AND expires_at > now()
               AND user_id = $3
               AND session_id = $4
             RETURNING id",
        )
        .bind(challenge_hash)
        .bind(purpose)
        .bind(user_id)
        .bind(session_id)
        .fetch_optional(self.pool())
        .await?;
        Ok(hit.is_some())
    }

    pub async fn passkey_user_handle_for(
        &self,
        user_id: i64,
        app_secret: &str,
    ) -> Result<[u8; 32], sqlx::Error> {
        let existing: Option<Vec<u8>> = sqlx::query_scalar(
            "SELECT user_handle FROM passkeys WHERE user_id = $1 ORDER BY id LIMIT 1",
        )
        .bind(user_id)
        .fetch_optional(self.pool())
        .await?;
        if let Some(bytes) = existing {
            if bytes.len() == 32 {
                let mut arr = [0u8; 32];
                arr.copy_from_slice(&bytes);
                return Ok(arr);
            }
        }
        Ok(moa_core::webauthn::user_handle_hmac(user_id, app_secret))
    }

    pub async fn list_live_passkeys(
        &self,
        user_id: i64,
        idle_days: i32,
    ) -> Result<Vec<PasskeySummaryRow>, sqlx::Error> {
        sqlx::query_as(
            "SELECT id, name, device_hint, transports, backup_eligible, backed_up,
                    created_at, last_used_at
             FROM passkeys
             WHERE user_id = $1
               AND revoked_at IS NULL
               AND COALESCE(last_used_at, created_at) > now() - make_interval(days => $2)
             ORDER BY created_at DESC, id DESC",
        )
        .bind(user_id)
        .bind(idle_days)
        .fetch_all(self.pool())
        .await
    }

    pub async fn list_live_passkey_credentials(
        &self,
        user_id: i64,
        idle_days: i32,
    ) -> Result<Vec<(Vec<u8>, Vec<String>)>, sqlx::Error> {
        sqlx::query_as(
            "SELECT credential_id, transports
             FROM passkeys
             WHERE user_id = $1
               AND revoked_at IS NULL
               AND COALESCE(last_used_at, created_at) > now() - make_interval(days => $2)
             ORDER BY id",
        )
        .bind(user_id)
        .bind(idle_days)
        .fetch_all(self.pool())
        .await
    }

    pub async fn insert_passkey_if_under_limit(
        &self,
        input: &NewPasskey<'_>,
        max_per_user: i64,
        idle_days: i32,
    ) -> Result<Result<PasskeySummaryRow, &'static str>, sqlx::Error> {
        let mut tx = self.pool().begin().await?;
        let _lock: Option<i64> = sqlx::query_scalar("SELECT id FROM users WHERE id = $1 FOR UPDATE")
            .bind(input.user_id)
            .fetch_optional(&mut *tx)
            .await?;

        let count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*)
             FROM passkeys
             WHERE user_id = $1
               AND revoked_at IS NULL
               AND COALESCE(last_used_at, created_at) > now() - make_interval(days => $2)",
        )
        .bind(input.user_id)
        .bind(idle_days)
        .fetch_one(&mut *tx)
        .await?;
        if count >= max_per_user {
            tx.rollback().await?;
            return Ok(Err("limit_reached"));
        }

        let res = sqlx::query_as::<_, PasskeySummaryRow>(
            "INSERT INTO passkeys
                (user_id, credential_id, public_key, alg, sign_count, user_handle,
                 backup_eligible, backed_up, transports, aaguid, name, device_hint)
             VALUES
                ($1, $2, $3, -7, $4, $5, $6, $7, $8, $9, $10, $11)
             RETURNING id, name, device_hint, transports, backup_eligible, backed_up,
                       created_at, last_used_at",
        )
        .bind(input.user_id)
        .bind(input.credential_id)
        .bind(input.public_key)
        .bind(input.sign_count)
        .bind(input.user_handle)
        .bind(input.backup_eligible)
        .bind(input.backed_up)
        .bind(input.transports)
        .bind(input.aaguid)
        .bind(input.name)
        .bind(input.device_hint)
        .fetch_one(&mut *tx)
        .await;

        match res {
            Ok(row) => {
                tx.commit().await?;
                Ok(Ok(row))
            }
            Err(e) if crate::is_unique_violation(&e) => {
                tx.rollback().await?;
                Ok(Err("duplicate_credential"))
            }
            Err(e) => Err(e),
        }
    }

    pub async fn find_live_passkey_by_credential_id(
        &self,
        credential_id: &[u8],
        idle_days: i32,
    ) -> Result<Option<PasskeyAuthRow>, sqlx::Error> {
        sqlx::query_as(
            "SELECT p.id, p.user_id, p.credential_id, p.public_key, p.sign_count,
                    p.user_handle, p.transports,
                    u.username, u.role, u.is_active, u.locked_until, u.expires_at
             FROM passkeys p
             JOIN users u ON u.id = p.user_id
             WHERE p.credential_id = $1
               AND p.revoked_at IS NULL
               AND COALESCE(p.last_used_at, p.created_at) > now() - make_interval(days => $2)",
        )
        .bind(credential_id)
        .bind(idle_days)
        .fetch_optional(self.pool())
        .await
    }

    pub async fn touch_passkey_sign_count(
        &self,
        passkey_id: i64,
        new_sign_count: i64,
    ) -> Result<(), sqlx::Error> {
        sqlx::query(
            "UPDATE passkeys SET sign_count = $2, last_used_at = now() WHERE id = $1",
        )
        .bind(passkey_id)
        .bind(new_sign_count)
        .execute(self.pool())
        .await?;
        Ok(())
    }

    pub async fn revoke_user_passkey(
        &self,
        passkey_id: i64,
        user_id: i64,
        revoked_by: i64,
        reason: &str,
    ) -> Result<bool, sqlx::Error> {
        let hit: Option<i64> = sqlx::query_scalar(
            "UPDATE passkeys
             SET revoked_at = now(), revoked_by = $3, revoke_reason = $4
             WHERE id = $1 AND user_id = $2 AND revoked_at IS NULL
             RETURNING id",
        )
        .bind(passkey_id)
        .bind(user_id)
        .bind(revoked_by)
        .bind(reason)
        .fetch_optional(self.pool())
        .await?;
        Ok(hit.is_some())
    }

    pub async fn revoke_all_passkeys_for_user(
        &self,
        user_id: i64,
        revoked_by: Option<i64>,
        reason: &str,
    ) -> Result<u64, sqlx::Error> {
        let res = sqlx::query(
            "UPDATE passkeys
             SET revoked_at = now(), revoked_by = $2, revoke_reason = $3
             WHERE user_id = $1 AND revoked_at IS NULL",
        )
        .bind(user_id)
        .bind(revoked_by)
        .bind(reason)
        .execute(self.pool())
        .await?;
        Ok(res.rows_affected())
    }
}

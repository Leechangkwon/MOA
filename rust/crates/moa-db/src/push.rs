use chrono::{DateTime, Utc};
use serde::Serialize;

use crate::Database;

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct PushSubscriptionRow {
    pub id: i64,
    pub host: String,
    pub device_hint: String,
    pub created_at: DateTime<Utc>,
    pub last_ok_at: Option<DateTime<Utc>>,
    pub fail_count: i32,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct AdminAlertSummary {
    pub pending_deletion_requests: i64,
    pub pending_access_requests: i64,
    pub pending_invite_requests: i64,
}

impl Database {
    pub async fn list_user_push_subscriptions(
        &self,
        user_id: i64,
    ) -> Result<Vec<PushSubscriptionRow>, sqlx::Error> {
        sqlx::query_as(
            "SELECT id, host, device_hint, created_at, last_ok_at, fail_count
             FROM alert_push_subscriptions
             WHERE user_id = $1 AND revoked_at IS NULL
             ORDER BY created_at DESC, id DESC",
        )
        .bind(user_id)
        .fetch_all(self.pool())
        .await
    }

    /// Inserts a push subscription, revoking any existing live row with the same endpoint first
    /// (`tbox_app` does not have DELETE on `alert_push_subscriptions`, only UPDATE on revoked_at/revoked_reason).
    pub async fn upsert_push_subscription(
        &self,
        user_id: i64,
        endpoint: &str,
        host: &str,
        p256dh: &[u8],
        auth: &[u8],
        device_hint: &str,
    ) -> Result<PushSubscriptionRow, sqlx::Error> {
        let mut tx = self.pool().begin().await?;
        sqlx::query(
            "UPDATE alert_push_subscriptions
             SET revoked_at = now(), revoked_reason = 'user'
             WHERE endpoint = $1 AND revoked_at IS NULL",
        )
        .bind(endpoint)
        .execute(&mut *tx)
        .await?;

        let row: PushSubscriptionRow = sqlx::query_as(
            "INSERT INTO alert_push_subscriptions
                (user_id, endpoint, host, p256dh, auth, device_hint)
             VALUES ($1, $2, $3, $4, $5, $6)
             RETURNING id, host, device_hint, created_at, last_ok_at, fail_count",
        )
        .bind(user_id)
        .bind(endpoint)
        .bind(host)
        .bind(p256dh)
        .bind(auth)
        .bind(device_hint)
        .fetch_one(&mut *tx)
        .await?;

        tx.commit().await?;
        Ok(row)
    }

    pub async fn revoke_user_push_subscription(
        &self,
        sub_id: i64,
        user_id: i64,
        reason: &str,
    ) -> Result<bool, sqlx::Error> {
        let hit: Option<i64> = sqlx::query_scalar(
            "UPDATE alert_push_subscriptions
             SET revoked_at = now(), revoked_reason = $3
             WHERE id = $1 AND user_id = $2 AND revoked_at IS NULL
             RETURNING id",
        )
        .bind(sub_id)
        .bind(user_id)
        .bind(reason)
        .fetch_optional(self.pool())
        .await?;
        Ok(hit.is_some())
    }

    pub async fn revoke_all_push_subscriptions_for_user(
        &self,
        user_id: i64,
        reason: &str,
    ) -> Result<u64, sqlx::Error> {
        let res = sqlx::query(
            "UPDATE alert_push_subscriptions
             SET revoked_at = now(), revoked_reason = $2
             WHERE user_id = $1 AND revoked_at IS NULL",
        )
        .bind(user_id)
        .bind(reason)
        .execute(self.pool())
        .await?;
        Ok(res.rows_affected())
    }

    pub async fn enqueue_push_outbox(&self, user_id: i64) -> Result<i64, sqlx::Error> {
        sqlx::query_scalar("INSERT INTO alert_push_outbox (user_id) VALUES ($1) RETURNING id")
            .bind(user_id)
            .fetch_one(self.pool())
            .await
    }

    pub async fn admin_alert_summary(&self) -> Result<AdminAlertSummary, sqlx::Error> {
        let pending_deletion_requests: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM account_deletion_requests WHERE status = 'pending'",
        )
        .fetch_one(self.pool())
        .await?;
        let pending_access_requests: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM access_requests WHERE status = 'pending'",
        )
        .fetch_one(self.pool())
        .await?;
        let pending_invite_requests: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM invite_requests WHERE status = 'pending'",
        )
        .fetch_one(self.pool())
        .await
        .unwrap_or(0);
        Ok(AdminAlertSummary {
            pending_deletion_requests,
            pending_access_requests,
            pending_invite_requests,
        })
    }
}

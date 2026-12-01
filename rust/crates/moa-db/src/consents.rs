use std::collections::HashMap;

use chrono::{DateTime, Utc};
use moa_core::authz::{decide_user_change, UserChangeDecision};
use serde::Serialize;

use crate::Database;

pub const REQUIRED_DOCS: [&str; 2] = ["terms", "privacy"];
pub const ALL_DOCS: [&str; 4] = ["terms", "privacy", "age14", "ai_overseas"];

#[derive(Debug, Clone, Serialize)]
pub struct ConsentDocLast {
    pub version: String,
    pub action: String,
    pub at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ConsentSummary {
    pub current: HashMap<String, String>,
    pub required: bool,
    pub ai_overseas: bool,
    pub consents: HashMap<String, Option<ConsentDocLast>>,
}

#[derive(Debug, Clone, sqlx::FromRow)]
struct LatestConsentRow {
    doc: String,
    version: String,
    action: String,
    at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct DeletionRequestRow {
    pub id: i64,
    pub user_id: i64,
    pub status: String,
    pub requested_at: DateTime<Utc>,
    pub processed_by: Option<i64>,
    pub processed_at: Option<DateTime<Utc>>,
    pub purged_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DeletionRemainingCounts {
    pub personal_pages: i64,
    pub memory_posts: i64,
    pub travel_plans: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct AdminDeletionRequestOut {
    pub id: i64,
    pub user_id: i64,
    pub username: String,
    pub display_name: Option<String>,
    pub status: String,
    pub requested_at: DateTime<Utc>,
    pub processed_at: Option<DateTime<Utc>>,
    pub purge_after: Option<DateTime<Utc>>,
    pub purged_at: Option<DateTime<Utc>>,
    pub processed_by_name: Option<String>,
    pub remaining: Option<DeletionRemainingCounts>,
}

#[derive(Debug, Clone, sqlx::FromRow)]
struct AdminDeletionDbRow {
    id: i64,
    user_id: i64,
    username: String,
    display_name: Option<String>,
    status: String,
    requested_at: DateTime<Utc>,
    processed_at: Option<DateTime<Utc>>,
    purge_after: Option<DateTime<Utc>>,
    purged_at: Option<DateTime<Utc>>,
    processed_by_name: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProcessedDeletionInfo {
    pub id: i64,
    pub status: String,
    pub requested_at: DateTime<Utc>,
    pub processed_at: DateTime<Utc>,
    pub purge_after: DateTime<Utc>,
}

#[derive(Debug, Clone)]
pub enum ProcessDeletionOutcome {
    Processed {
        request: ProcessedDeletionInfo,
        target_user_id: i64,
        target_username: String,
        sessions_revoked: u64,
        device_keys_revoked: u64,
        program_keys_revoked: u64,
    },
    NotFound,
    NotPending {
        user_id: i64,
        username: String,
    },
    Denied {
        user_id: i64,
        username: String,
        reason: &'static str,
    },
}

impl Database {
    pub async fn consent_summary(
        &self,
        user_id: i64,
        versions: &HashMap<String, String>,
    ) -> Result<ConsentSummary, sqlx::Error> {
        let rows: Vec<LatestConsentRow> = sqlx::query_as(
            "SELECT DISTINCT ON (doc) doc, version, action, at
             FROM user_consents
             WHERE user_id = $1
             ORDER BY doc, id DESC",
        )
        .bind(user_id)
        .fetch_all(self.pool())
        .await?;

        let mut latest = HashMap::new();
        for row in rows {
            latest.insert(row.doc.clone(), row);
        }

        let terms_ver = versions
            .get("terms")
            .cloned()
            .unwrap_or_else(|| "2026-10-08".to_string());
        let privacy_ver = versions
            .get("privacy")
            .cloned()
            .unwrap_or_else(|| "2026-11-06".to_string());
        let ai_ver = versions
            .get("ai_overseas")
            .cloned()
            .unwrap_or_else(|| "2026-10-08".to_string());

        let mut current = HashMap::new();
        current.insert("terms".to_string(), terms_ver.clone());
        current.insert("privacy".to_string(), privacy_ver.clone());
        current.insert("ai_overseas".to_string(), ai_ver.clone());

        let mut consents_map = HashMap::new();
        for doc in ALL_DOCS {
            let entry = latest.get(doc).and_then(|r| {
                if doc == "ai_overseas" && (r.action != "agree" || r.version != ai_ver) {
                    return None;
                }
                Some(ConsentDocLast {
                    version: r.version.clone(),
                    action: r.action.clone(),
                    at: r.at,
                })
            });
            consents_map.insert(doc.to_string(), entry);
        }

        let terms_ok = latest
            .get("terms")
            .is_some_and(|r| r.action == "agree" && r.version == terms_ver);
        let privacy_ok = latest
            .get("privacy")
            .is_some_and(|r| r.action == "agree" && r.version == privacy_ver);
        let ai_agreed = latest
            .get("ai_overseas")
            .is_some_and(|r| r.action == "agree" && r.version == ai_ver);

        Ok(ConsentSummary {
            current,
            required: !(terms_ok && privacy_ok),
            ai_overseas: ai_agreed,
            consents: consents_map,
        })
    }

    pub async fn needs_consent(
        &self,
        user_id: i64,
        versions: &HashMap<String, String>,
    ) -> Result<bool, sqlx::Error> {
        Ok(self.consent_summary(user_id, versions).await?.required)
    }

    pub async fn ai_overseas_agreed(
        &self,
        user_id: i64,
        ai_version: &str,
    ) -> Result<bool, sqlx::Error> {
        let row: Option<(String, String)> = sqlx::query_as(
            "SELECT action, version
             FROM user_consents
             WHERE user_id = $1 AND doc = 'ai_overseas'
             ORDER BY id DESC
             LIMIT 1",
        )
        .bind(user_id)
        .fetch_optional(self.pool())
        .await?;
        Ok(row.is_some_and(|(action, ver)| action == "agree" && ver == ai_version))
    }

    pub async fn record_consent_action_tx(
        &self,
        user_id: i64,
        doc: &str,
        action: &str,
        versions: &HashMap<String, String>,
        ip: Option<&str>,
    ) -> Result<(bool, ConsentSummary), sqlx::Error> {
        let mut tx = self.pool().begin().await?;
        sqlx::query("SELECT pg_advisory_xact_lock(1313, $1::integer)")
            .bind(user_id as i32)
            .execute(&mut *tx)
            .await?;

        let rows: Vec<LatestConsentRow> = sqlx::query_as(
            "SELECT DISTINCT ON (doc) doc, version, action, at
             FROM user_consents
             WHERE user_id = $1
             ORDER BY doc, id DESC",
        )
        .bind(user_id)
        .fetch_all(&mut *tx)
        .await?;

        let mut latest = HashMap::new();
        for r in rows {
            latest.insert(r.doc.clone(), r);
        }

        let terms_ver = versions
            .get("terms")
            .cloned()
            .unwrap_or_else(|| "2026-10-08".to_string());
        let privacy_ver = versions
            .get("privacy")
            .cloned()
            .unwrap_or_else(|| "2026-11-06".to_string());
        let ai_ver = versions
            .get("ai_overseas")
            .cloned()
            .unwrap_or_else(|| "2026-10-08".to_string());

        let mut changed = false;
        if doc == "terms" && action == "agree" {
            let terms_ok = latest
                .get("terms")
                .is_some_and(|r| r.action == "agree" && r.version == terms_ver);
            let privacy_ok = latest
                .get("privacy")
                .is_some_and(|r| r.action == "agree" && r.version == privacy_ver);
            if !terms_ok || !privacy_ok {
                for (d, v) in [("terms", &terms_ver), ("privacy", &privacy_ver)] {
                    sqlx::query(
                        "INSERT INTO user_consents (user_id, doc, version, action, ip)
                         VALUES ($1, $2, $3, 'agree', NULLIF($4, '')::inet)",
                    )
                    .bind(user_id)
                    .bind(d)
                    .bind(v)
                    .bind(ip.unwrap_or(""))
                    .execute(&mut *tx)
                    .await?;
                }
                changed = true;
            }
        } else if doc == "ai_overseas" && matches!(action, "agree" | "withdraw") {
            let currently_agreed = latest
                .get("ai_overseas")
                .is_some_and(|r| r.action == "agree" && r.version == ai_ver);
            if (action == "agree") != currently_agreed {
                sqlx::query(
                    "INSERT INTO user_consents (user_id, doc, version, action, ip)
                     VALUES ($1, 'ai_overseas', $2, $3, NULLIF($4, '')::inet)",
                )
                .bind(user_id)
                .bind(&ai_ver)
                .bind(action)
                .bind(ip.unwrap_or(""))
                .execute(&mut *tx)
                .await?;
                changed = true;
            }
        }

        tx.commit().await?;
        let summary = self.consent_summary(user_id, versions).await?;
        Ok((changed, summary))
    }

    pub async fn get_open_deletion_request(
        &self,
        user_id: i64,
    ) -> Result<Option<DeletionRequestRow>, sqlx::Error> {
        sqlx::query_as(
            "SELECT id, user_id, status, requested_at, processed_by, processed_at, purged_at
             FROM account_deletion_requests
             WHERE user_id = $1 AND status IN ('pending', 'processed')
             ORDER BY id DESC
             LIMIT 1",
        )
        .bind(user_id)
        .fetch_optional(self.pool())
        .await
    }

    pub async fn create_deletion_request(
        &self,
        user_id: i64,
    ) -> Result<DeletionRequestRow, sqlx::Error> {
        sqlx::query_as(
            "INSERT INTO account_deletion_requests (user_id)
             VALUES ($1)
             RETURNING id, user_id, status, requested_at, processed_by, processed_at, purged_at",
        )
        .bind(user_id)
        .fetch_one(self.pool())
        .await
    }

    pub async fn list_deletion_requests_for_admin(
        &self,
    ) -> Result<Vec<AdminDeletionRequestOut>, sqlx::Error> {
        let rows: Vec<AdminDeletionDbRow> = sqlx::query_as(
            "SELECT q.id, q.user_id, u.username, u.display_name, q.status,
                    q.requested_at, q.processed_at,
                    q.processed_at + interval '30 days' AS purge_after,
                    q.purged_at, pb.username AS processed_by_name
             FROM account_deletion_requests q
             JOIN users u ON u.id = q.user_id
             LEFT JOIN users pb ON pb.id = q.processed_by
             WHERE q.status IN ('pending', 'processed')
                OR q.purged_at > now() - interval '90 days'
             ORDER BY (q.status = 'pending') DESC, q.requested_at DESC, q.id DESC
             LIMIT 200",
        )
        .fetch_all(self.pool())
        .await?;

        let has_community_tables: bool = sqlx::query_scalar(
            "SELECT to_regclass('community.pages') IS NOT NULL
                    AND to_regclass('community.spaces') IS NOT NULL
                    AND to_regclass('community.memory_posts') IS NOT NULL
                    AND to_regclass('community.travel_plans') IS NOT NULL",
        )
        .fetch_one(self.pool())
        .await
        .unwrap_or(false);

        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            let is_open = matches!(row.status.as_str(), "pending" | "processed");
            let remaining = if is_open && has_community_tables {
                let personal_pages: i64 = sqlx::query_scalar(
                    "SELECT count(*)
                     FROM community.pages p
                     JOIN community.spaces s ON s.id = p.space_id
                     WHERE s.kind = 'personal'
                       AND s.owner_user_id = $1
                       AND p.deleted_at IS NULL
                       AND p.purged_at IS NULL
                       AND p.visibility <> 'published'",
                )
                .bind(row.user_id)
                .fetch_one(self.pool())
                .await
                .unwrap_or(0);
                let memory_posts: i64 = sqlx::query_scalar(
                    "SELECT count(*) FROM community.memory_posts
                     WHERE owner_user_id = $1 AND deleted_at IS NULL",
                )
                .bind(row.user_id)
                .fetch_one(self.pool())
                .await
                .unwrap_or(0);
                let travel_plans: i64 = sqlx::query_scalar(
                    "SELECT count(*) FROM community.travel_plans
                     WHERE owner_user_id = $1 AND deleted_at IS NULL",
                )
                .bind(row.user_id)
                .fetch_one(self.pool())
                .await
                .unwrap_or(0);
                Some(DeletionRemainingCounts {
                    personal_pages,
                    memory_posts,
                    travel_plans,
                })
            } else if is_open {
                Some(DeletionRemainingCounts {
                    personal_pages: 0,
                    memory_posts: 0,
                    travel_plans: 0,
                })
            } else {
                None
            };

            out.push(AdminDeletionRequestOut {
                id: row.id,
                user_id: row.user_id,
                username: row.username,
                display_name: row.display_name,
                status: row.status,
                requested_at: row.requested_at,
                processed_at: row.processed_at,
                purge_after: row.purge_after,
                purged_at: row.purged_at,
                processed_by_name: row.processed_by_name,
                remaining,
            });
        }
        Ok(out)
    }

    pub async fn process_deletion_request(
        &self,
        request_id: i64,
        admin_id: i64,
        unreachable_hash: &str,
    ) -> Result<ProcessDeletionOutcome, sqlx::Error> {
        let mut tx = self.pool().begin().await?;
        let req_row: Option<(i64, i64, String)> = sqlx::query_as(
            "SELECT id, user_id, status
             FROM account_deletion_requests
             WHERE id = $1
             FOR UPDATE",
        )
        .bind(request_id)
        .fetch_optional(&mut *tx)
        .await?;

        let Some((id, target_user_id, status)) = req_row else {
            tx.rollback().await?;
            return Ok(ProcessDeletionOutcome::NotFound);
        };

        let target_row: Option<(i64, String, String, bool, Option<DateTime<Utc>>)> =
            sqlx::query_as(
                "SELECT id, username, role, is_active, expires_at
                 FROM users
                 WHERE id = $1
                 FOR UPDATE",
            )
            .bind(target_user_id)
            .fetch_optional(&mut *tx)
            .await?;

        let Some((_uid, username, role, is_active, expires_at)) = target_row else {
            tx.rollback().await?;
            return Ok(ProcessDeletionOutcome::NotFound);
        };

        if status != "pending" {
            tx.rollback().await?;
            return Ok(ProcessDeletionOutcome::NotPending {
                user_id: target_user_id,
                username,
            });
        }

        let active_admins: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM users
             WHERE role = 'Admin' AND is_active
               AND (expires_at IS NULL OR expires_at > now())",
        )
        .fetch_one(&mut *tx)
        .await?;
        let target_is_active_admin =
            role == "Admin" && is_active && expires_at.is_none_or(|t| t > Utc::now());

        if let UserChangeDecision::Deny(reason) = decide_user_change(
            admin_id,
            target_user_id,
            None,
            Some(false),
            active_admins,
            target_is_active_admin,
        ) {
            tx.rollback().await?;
            return Ok(ProcessDeletionOutcome::Denied {
                user_id: target_user_id,
                username,
                reason,
            });
        }

        sqlx::query(
            "UPDATE users
             SET is_active = false,
                 password_hash = $2,
                 mfa_secret = NULL,
                 mfa_enabled = false,
                 mfa_last_step = NULL,
                 must_change_password = false,
                 mfa_setup_required = false,
                 mfa_recovery_required = false,
                 temp_password_issued_at = NULL,
                 failed_count = 0,
                 locked_until = NULL,
                 updated_at = now()
             WHERE id = $1",
        )
        .bind(target_user_id)
        .bind(unreachable_hash)
        .execute(&mut *tx)
        .await?;

        let sessions_revoked = sqlx::query("DELETE FROM sessions WHERE user_id = $1")
            .bind(target_user_id)
            .execute(&mut *tx)
            .await?
            .rows_affected();

        let device_keys_revoked = sqlx::query(
            "UPDATE passkeys
             SET revoked_at = now(), revoked_by = $2, revoke_reason = 'deactivate'
             WHERE user_id = $1 AND revoked_at IS NULL",
        )
        .bind(target_user_id)
        .bind(admin_id)
        .execute(&mut *tx)
        .await?
        .rows_affected();

        let program_keys_revoked = sqlx::query(
            "UPDATE api_tokens
             SET revoked_at = now(), revoked_by = $2
             WHERE user_id = $1 AND revoked_at IS NULL",
        )
        .bind(target_user_id)
        .bind(admin_id)
        .execute(&mut *tx)
        .await?
        .rows_affected();

        sqlx::query("DELETE FROM session_links WHERE user_id = $1")
            .bind(target_user_id)
            .execute(&mut *tx)
            .await?;

        sqlx::query("DELETE FROM passkey_challenges WHERE user_id = $1")
            .bind(target_user_id)
            .execute(&mut *tx)
            .await?;

        let has_mcp: bool =
            sqlx::query_scalar("SELECT to_regclass('public.mcp_grants') IS NOT NULL")
                .fetch_one(&mut *tx)
                .await
                .unwrap_or(false);
        if has_mcp {
            sqlx::query("DELETE FROM mcp_pending WHERE user_id = $1")
                .bind(target_user_id)
                .execute(&mut *tx)
                .await?;
            sqlx::query("DELETE FROM mcp_grants WHERE user_id = $1")
                .bind(target_user_id)
                .execute(&mut *tx)
                .await?;
        }

        sqlx::query(
            "UPDATE alert_push_subscriptions
             SET revoked_at = now(), revoked_reason = 'not_admin'
             WHERE user_id = $1 AND revoked_at IS NULL",
        )
        .bind(target_user_id)
        .execute(&mut *tx)
        .await?;

        let done: (i64, String, DateTime<Utc>, DateTime<Utc>, DateTime<Utc>) = sqlx::query_as(
            "UPDATE account_deletion_requests
             SET status = 'processed', processed_by = $2, processed_at = now()
             WHERE id = $1 AND status = 'pending'
             RETURNING id, status, requested_at, processed_at,
                       processed_at + interval '30 days' AS purge_after",
        )
        .bind(id)
        .bind(admin_id)
        .fetch_one(&mut *tx)
        .await?;

        tx.commit().await?;
        Ok(ProcessDeletionOutcome::Processed {
            request: ProcessedDeletionInfo {
                id: done.0,
                status: done.1,
                requested_at: done.2,
                processed_at: done.3,
                purge_after: done.4,
            },
            target_user_id,
            target_username: username,
            sessions_revoked,
            device_keys_revoked,
            program_keys_revoked,
        })
    }
}

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use moa_core::authz::{can_admin, can_community_write, PermissionSpec};
use moa_core::security::sha256_hex;
use serde::Serialize;
use serde_json::Value;
use uuid::Uuid;

use crate::{is_unique_violation, Database};

fn sha256_str(input: &str) -> String {
    sha256_hex(input.as_bytes())
}

// ─── Launcher / Onboarding Models & Helpers ──────────────────────────────────

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct MemberInviteListRow {
    pub id: i64,
    pub label: String,
    pub team_id: Option<i64>,
    pub team_name: Option<String>,
    pub created_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    pub max_uses: i32,
    pub used_count: i32,
    pub revoked_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, sqlx::FromRow)]
struct ValidInviteRow {
    pub id: i64,
    pub team_id: Option<i64>,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct InviteRequestListRow {
    pub id: i64,
    pub name: String,
    pub org: String,
    pub reason: String,
    pub status: String,
    pub created_at: DateTime<Utc>,
    pub decided_at: Option<DateTime<Utc>>,
    pub team_id: Option<i64>,
    pub team_name: Option<String>,
    pub decision_note: Option<String>,
    pub issued_count: i32,
    #[sqlx(rename = "decided_by_name")]
    pub decided_by: Option<String>,
    pub joined: bool,
}

#[derive(Debug, Clone, sqlx::FromRow)]
struct InviteRequestStatusDbRow {
    pub id: i64,
    pub status: String,
    pub team_id: Option<i64>,
    pub decided_by: Option<i64>,
    pub invite_id: Option<i64>,
    pub issued_count: i32,
    pub invite_used: Option<i32>,
    pub invite_max: Option<i32>,
    pub invite_live: bool,
}

#[derive(Debug, Clone)]
pub enum InviteRequestCreateOutcome {
    RateLimited { retry_1h: bool },
    TooManyOpen,
    Honeypot,
    Created { id: i64 },
}

#[derive(Debug, Clone)]
pub enum InviteRequestStatusOutcome {
    NotFound,
    Open,
    Rejected,
    Joined,
    ApprovedPreview { issued: bool },
    IssueLimitReached { id: i64 },
    TeamInactive,
    Issued {
        request_id: i64,
        invite_id: i64,
        issued_count: i32,
        revoked_previous: bool,
        team_id: Option<i64>,
    },
}

#[derive(Debug, Clone)]
pub enum RegisterMemberOutcome {
    InviteInvalid,
    UsernameTaken,
    Registered {
        user_id: i64,
        team_id: Option<i64>,
    },
}

#[derive(Debug, Clone)]
pub enum DecideInviteRequestOutcome {
    NotFound,
    AlreadyDecided,
    Decided { status: String },
}

// ─── Product Spaces Models ───────────────────────────────────────────────────

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct ProductSpaceRow {
    pub id: Uuid,
    pub name: String,
    pub kind: String,
    pub status: String,
    pub created_by: i64,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub role: String,
    pub member_active: bool,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct ProductSpaceMemberRow {
    pub user_id: i64,
    pub role: String,
    pub username: String,
    pub display_name: Option<String>,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct ProductSpaceInviteRow {
    pub id: Uuid,
    pub role: String,
    pub expires_at: DateTime<Utc>,
    pub max_uses: i32,
    pub uses: i32,
    pub revoked_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct ProductSpaceInviteCreatedRow {
    pub id: Uuid,
    pub role: String,
    pub expires_at: DateTime<Utc>,
    pub max_uses: i32,
    pub uses: i32,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct ProductSpaceItemRow {
    pub id: Uuid,
    pub space_id: Uuid,
    pub space_name: String,
    pub space_status: String,
    pub role: String,
    pub member_active: bool,
    pub kind: String,
    pub title: String,
    pub body: String,
    pub status: String,
    pub assignee_id: Option<i64>,
    pub due_at: Option<DateTime<Utc>>,
    pub starts_at: Option<DateTime<Utc>>,
    pub ends_at: Option<DateTime<Utc>>,
    pub file_id: Option<Uuid>,
    pub revision: i32,
    pub created_by: i64,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone)]
pub enum ProductSpaceError {
    NotFound,
    Forbidden,
    Conflict(&'static str),
    BadRequest(&'static str),
    TooMany(&'static str),
}

// ─── Messenger / AI / Assist Models ──────────────────────────────────────────

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct MessengerPersonRow {
    pub id: i64,
    pub username: String,
    pub display_name: Option<String>,
    pub unread: i64,
    pub last_id: Option<i64>,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct MessengerPeerRow {
    pub id: i64,
    pub username: String,
    pub display_name: Option<String>,
    pub role: String,
    pub team_id: Option<i64>,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct DirectMessageRow {
    pub id: i64,
    pub sender_id: i64,
    pub body: String,
    pub sent_at: DateTime<Utc>,
    pub read_at: Option<DateTime<Utc>>,
    pub ai_attachment_id: Option<Uuid>,
}

#[derive(Debug, Clone)]
pub enum SendMessageOutcome {
    IdempotentReplay { id: i64 },
    Conflict(&'static str),
    AttachmentNotFound,
    RateLimited,
    Sent { id: i64 },
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct MemberAiSettingsRow {
    pub enabled: bool,
    pub user_daily: i32,
    pub site_daily: i32,
    pub image_enabled: bool,
    pub image_user_daily: i32,
    pub image_site_daily: i32,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct MemberAiUsageRow {
    pub site_used: i64,
    pub user_used: i64,
    pub total_tokens: i64,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct MemberAiImageUsageRow {
    pub site_used: i64,
    pub user_used: i64,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct MemberAiThreadRow {
    pub id: i64,
    pub title: String,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct MemberAiTurnRow {
    pub id: i64,
    pub thread_id: i64,
    pub request_id: Uuid,
    pub prompt: String,
    pub answer: Option<String>,
    pub state: String,
    pub error_code: Option<String>,
    pub created_at: DateTime<Utc>,
    pub finished_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct MemberAiAssistRow {
    pub id: Uuid,
    pub request_id: Uuid,
    pub peer_id: i64,
    pub action: String,
    pub input: String,
    pub language: String,
    pub aspect: String,
    pub source_message_id: Option<i64>,
    pub state: String,
    pub result: Option<String>,
    pub error_code: Option<String>,
    pub stored_name: Option<String>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct MemberAssistAttachmentRow {
    pub stored_name: String,
    pub image_mime: String,
    pub image_sha256: String,
}

#[derive(Debug, Clone)]
pub enum ReserveAiTurnOutcome {
    Existing(MemberAiTurnRow),
    Conflict,
    NotFound,
    Denied(&'static str, u16),
    Reserved(MemberAiTurnRow),
}

#[derive(Debug, Clone)]
pub enum ReserveAssistOutcome {
    Existing(MemberAiAssistRow),
    Conflict,
    Denied(&'static str, u16),
    Reserved(MemberAiAssistRow),
}

struct FileVisibilityParams {
    allow_public: bool,
    allow_internal: bool,
    allow_team: bool,
    allow_admin_only: bool,
    is_admin: bool,
    user_team_id: Option<i64>,
    priv_ids: Vec<i64>,
}

impl Database {
    async fn file_visibility_params(
        &self,
        user_id: i64,
        role: &str,
        team_id: Option<i64>,
        perms: &[PermissionSpec],
    ) -> FileVisibilityParams {
        let can_lvl = |lvl: &str| perms.iter().any(|p| p.access_level == lvl && p.can_read);
        let priv_ids = self.visible_private_file_ids(user_id).await.unwrap_or_default();
        FileVisibilityParams {
            allow_public: can_lvl("public"),
            allow_internal: can_lvl("internal"),
            allow_team: can_lvl("team"),
            allow_admin_only: can_lvl("admin-only") && can_admin(role),
            is_admin: can_admin(role),
            user_team_id: team_id,
            priv_ids,
        }
    }

    // ─── Guide Journey (Launcher) ────────────────────────────────────────────

    pub async fn guide_journey_ready(&self) -> bool {
        sqlx::query_scalar::<_, bool>("SELECT to_regclass('community.guide_journeys') IS NOT NULL")
            .fetch_one(&self.pool)
            .await
            .unwrap_or(false)
    }

    pub async fn guide_journey_resume(&self, user_id: i64) -> Option<String> {
        sqlx::query_scalar::<_, String>(
            "SELECT journey FROM community.guide_journeys \
             WHERE user_id = $1 AND status IN ('active', 'paused') \
             ORDER BY (status = 'active') DESC, updated_at DESC \
             LIMIT 1",
        )
        .bind(user_id)
        .fetch_optional(&self.pool)
        .await
        .ok()
        .flatten()
    }

    // ─── Member Rate Limits, Settings, Invites, Requests, Registration ───────

    pub async fn hit_member_rate_limit(&self, kind: &str, identity: &str) -> Result<i32, sqlx::Error> {
        let key_hash = sha256_str(&format!("{kind}:{identity}"));
        sqlx::query_scalar(
            "INSERT INTO member_rate_limits (key_hash) VALUES ($1) \
             ON CONFLICT (key_hash) DO UPDATE SET \
               hits = CASE WHEN member_rate_limits.window_start < now() - interval '1 minute' THEN 1 ELSE member_rate_limits.hits + 1 END, \
               window_start = CASE WHEN member_rate_limits.window_start < now() - interval '1 minute' THEN now() ELSE member_rate_limits.window_start END \
             RETURNING hits",
        )
        .bind(key_hash)
        .fetch_one(&self.pool)
        .await
    }

    pub async fn get_buddy_download_url(&self) -> Result<Option<String>, sqlx::Error> {
        let val: Option<String> = sqlx::query_scalar(
            "SELECT value FROM member_settings WHERE key = 'buddy_download_url'",
        )
        .fetch_optional(&self.pool)
        .await?;
        Ok(val.filter(|s| !s.is_empty()))
    }

    pub async fn set_buddy_download_url(&self, url: &str) -> Result<(), sqlx::Error> {
        sqlx::query(
            "INSERT INTO member_settings (key, value) VALUES ('buddy_download_url', $1) \
             ON CONFLICT (key) DO UPDATE SET value = EXCLUDED.value, updated_at = now()",
        )
        .bind(url)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn is_active_team(&self, team_id: Option<i64>) -> Result<bool, sqlx::Error> {
        let Some(tid) = team_id else {
            return Ok(true);
        };
        let found: Option<i64> =
            sqlx::query_scalar("SELECT id FROM teams WHERE id = $1 AND is_active")
                .bind(tid)
                .fetch_optional(&self.pool)
                .await?;
        Ok(found.is_some())
    }

    pub async fn list_member_invites(&self) -> Result<Vec<MemberInviteListRow>, sqlx::Error> {
        sqlx::query_as::<_, MemberInviteListRow>(
            "SELECT i.id, i.label, i.team_id, t.name AS team_name, i.created_at, i.expires_at, \
                    i.max_uses, i.used_count, i.revoked_at \
             FROM member_invites i \
             LEFT JOIN teams t ON t.id = i.team_id \
             ORDER BY i.id DESC LIMIT 100",
        )
        .fetch_all(&self.pool)
        .await
    }

    pub async fn issue_member_invite(
        &self,
        created_by: i64,
        label: &str,
        team_id: Option<i64>,
        max_uses: i32,
        days: i32,
        code_hash: &str,
    ) -> Result<(i64, DateTime<Utc>), sqlx::Error> {
        sqlx::query_as(
            "INSERT INTO member_invites (code_hash, label, team_id, created_by, expires_at, max_uses) \
             VALUES ($1, $2, $3, $4, now() + make_interval(days => $5::int), $6) \
             RETURNING id, expires_at",
        )
        .bind(code_hash)
        .bind(label)
        .bind(team_id)
        .bind(created_by)
        .bind(days)
        .bind(max_uses)
        .fetch_one(&self.pool)
        .await
    }

    pub async fn revoke_member_invite(&self, id: i64) -> Result<(), sqlx::Error> {
        sqlx::query("UPDATE member_invites SET revoked_at = now() WHERE id = $1 AND revoked_at IS NULL")
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn check_member_invite_usable(&self, code_hash: &str) -> Result<bool, sqlx::Error> {
        let found: Option<i64> = sqlx::query_scalar(
            "SELECT i.id \
             FROM member_invites i \
             JOIN users creator ON creator.id = i.created_by \
             WHERE i.code_hash = $1 \
               AND i.revoked_at IS NULL \
               AND i.expires_at > now() \
               AND i.used_count < i.max_uses \
               AND creator.is_active \
               AND creator.role = 'Admin' \
               AND (creator.expires_at IS NULL OR creator.expires_at > now()) \
               AND (i.team_id IS NULL OR EXISTS (SELECT 1 FROM teams t WHERE t.id = i.team_id AND t.is_active))",
        )
        .bind(code_hash)
        .fetch_optional(&self.pool)
        .await?;
        Ok(found.is_some())
    }

    pub async fn is_username_available(&self, username: &str) -> Result<bool, sqlx::Error> {
        let found: Option<i64> = sqlx::query_scalar("SELECT id FROM users WHERE username = $1")
            .bind(username)
            .fetch_optional(&self.pool)
            .await?;
        Ok(found.is_none())
    }

    pub async fn register_invited_member_tx(
        &self,
        code_hash: &str,
        username: &str,
        display_name: &str,
        password_hash: &str,
        legal_versions: &HashMap<String, String>,
        ip: Option<&str>,
    ) -> Result<RegisterMemberOutcome, sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        let invite: Option<ValidInviteRow> = sqlx::query_as(
            "SELECT i.id, i.team_id \
             FROM member_invites i \
             JOIN users creator ON creator.id = i.created_by \
             WHERE i.code_hash = $1 \
               AND i.revoked_at IS NULL \
               AND i.expires_at > now() \
               AND i.used_count < i.max_uses \
               AND creator.is_active \
               AND creator.role = 'Admin' \
               AND (creator.expires_at IS NULL OR creator.expires_at > now()) \
               AND (i.team_id IS NULL OR EXISTS (SELECT 1 FROM teams t WHERE t.id = i.team_id AND t.is_active)) \
             FOR UPDATE OF i",
        )
        .bind(code_hash)
        .fetch_optional(&mut *tx)
        .await?;

        let Some(inv) = invite else {
            tx.rollback().await?;
            return Ok(RegisterMemberOutcome::InviteInvalid);
        };

        let insert_res = sqlx::query_scalar::<_, i64>(
            "INSERT INTO users (username, display_name, password_hash, role, team_id, must_change_password, mfa_setup_required, password_changed_at, invited_account) \
             VALUES ($1, $2, $3, 'Employee', $4, false, false, now(), true) \
             RETURNING id",
        )
        .bind(username)
        .bind(display_name)
        .bind(password_hash)
        .bind(inv.team_id)
        .fetch_one(&mut *tx)
        .await;

        let user_id = match insert_res {
            Ok(id) => id,
            Err(e) if is_unique_violation(&e) => {
                tx.rollback().await?;
                return Ok(RegisterMemberOutcome::UsernameTaken);
            }
            Err(e) => {
                tx.rollback().await?;
                return Err(e);
            }
        };

        sqlx::query("UPDATE member_invites SET used_count = used_count + 1 WHERE id = $1")
            .bind(inv.id)
            .execute(&mut *tx)
            .await?;

        for (doc, fallback) in [("terms", "2026-10-08"), ("privacy", "2026-11-06"), ("age14", "2026-10-08")] {
            let ver = legal_versions.get(doc).map(String::as_str).unwrap_or(fallback);
            sqlx::query(
                "INSERT INTO user_consents (user_id, doc, version, action, ip) \
                 VALUES ($1, $2, $3, 'agree', $4::inet)",
            )
            .bind(user_id)
            .bind(doc)
            .bind(ver)
            .bind(ip)
            .execute(&mut *tx)
            .await?;
        }

        tx.commit().await?;
        Ok(RegisterMemberOutcome::Registered {
            user_id,
            team_id: inv.team_id,
        })
    }

    pub async fn create_invite_request_tx(
        &self,
        ip: Option<&str>,
        name: &str,
        org: &str,
        reason: &str,
        status_hash: &str,
        trapped: bool,
    ) -> Result<InviteRequestCreateOutcome, sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        sqlx::query("SELECT pg_advisory_xact_lock(hashtext('qaredi.invite_requests'))")
            .execute(&mut *tx)
            .await?;

        let (hour, day, open): (i64, i64, i64) = sqlx::query_as(
            "SELECT \
               (SELECT count(*) FROM invite_requests WHERE ip IS NOT DISTINCT FROM $1::inet AND created_at > now() - interval '1 hour') \
               + (SELECT count(*) FROM audit_logs WHERE action = 'invite_request.create' AND result = 'deny' AND reason = 'honeypot' AND ip IS NOT DISTINCT FROM $1::inet AND happened_at > now() - interval '1 hour'), \
               (SELECT count(*) FROM invite_requests WHERE ip IS NOT DISTINCT FROM $1::inet AND created_at > now() - interval '24 hours') \
               + (SELECT count(*) FROM audit_logs WHERE action = 'invite_request.create' AND result = 'deny' AND reason = 'honeypot' AND ip IS NOT DISTINCT FROM $1::inet AND happened_at > now() - interval '24 hours'), \
               (SELECT count(*) FROM invite_requests WHERE status = 'open')",
        )
        .bind(ip)
        .fetch_one(&mut *tx)
        .await?;

        if hour >= 3 || day >= 5 {
            tx.rollback().await?;
            return Ok(InviteRequestCreateOutcome::RateLimited { retry_1h: hour >= 3 });
        }
        if open >= 200 {
            tx.rollback().await?;
            return Ok(InviteRequestCreateOutcome::TooManyOpen);
        }
        if trapped {
            tx.rollback().await?;
            return Ok(InviteRequestCreateOutcome::Honeypot);
        }

        // Column-level INSERT privileges only allow (name, org, reason, status_hash, ip).
        let id: i64 = sqlx::query_scalar(
            "INSERT INTO invite_requests (name, org, reason, status_hash, ip) \
             VALUES ($1, $2, $3, $4, $5::inet) \
             RETURNING id",
        )
        .bind(name)
        .bind(org)
        .bind(reason)
        .bind(status_hash)
        .bind(ip)
        .fetch_one(&mut *tx)
        .await?;

        tx.commit().await?;
        Ok(InviteRequestCreateOutcome::Created { id })
    }

    pub async fn check_or_issue_invite_request_status_tx(
        &self,
        status_hash: &str,
        issue: bool,
        new_code_hash: Option<&str>,
    ) -> Result<InviteRequestStatusOutcome, sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        let req: Option<InviteRequestStatusDbRow> = sqlx::query_as(
            "SELECT r.id, r.status, r.team_id, r.decided_by, r.invite_id, r.issued_count, \
                    i.used_count AS invite_used, i.max_uses AS invite_max, \
                    (i.id IS NOT NULL AND i.revoked_at IS NULL AND i.expires_at > now() AND i.used_count < i.max_uses) AS invite_live \
             FROM invite_requests r \
             LEFT JOIN member_invites i ON i.id = r.invite_id \
             WHERE r.status_hash = $1 \
             FOR UPDATE OF r",
        )
        .bind(status_hash)
        .fetch_optional(&mut *tx)
        .await?;

        let Some(r) = req else {
            tx.rollback().await?;
            return Ok(InviteRequestStatusOutcome::NotFound);
        };
        if r.status != "approved" {
            tx.commit().await?;
            return Ok(if r.status == "rejected" {
                InviteRequestStatusOutcome::Rejected
            } else {
                InviteRequestStatusOutcome::Open
            });
        }
        if let (Some(_), Some(used), Some(max)) = (r.invite_id, r.invite_used, r.invite_max) {
            if used >= max {
                tx.commit().await?;
                return Ok(InviteRequestStatusOutcome::Joined);
            }
        }
        if !issue {
            tx.commit().await?;
            return Ok(InviteRequestStatusOutcome::ApprovedPreview {
                issued: r.invite_live,
            });
        }
        if r.issued_count >= 3 {
            tx.rollback().await?;
            return Ok(InviteRequestStatusOutcome::IssueLimitReached { id: r.id });
        }
        if let Some(tid) = r.team_id {
            let active: Option<i64> =
                sqlx::query_scalar("SELECT id FROM teams WHERE id = $1 AND is_active")
                    .bind(tid)
                    .fetch_optional(&mut *tx)
                    .await?;
            if active.is_none() {
                tx.rollback().await?;
                return Ok(InviteRequestStatusOutcome::TeamInactive);
            }
        }

        let mut revoked_previous = false;
        if let Some(prev_id) = r.invite_id {
            let res = sqlx::query(
                "UPDATE member_invites SET revoked_at = now() WHERE id = $1 AND revoked_at IS NULL",
            )
            .bind(prev_id)
            .execute(&mut *tx)
            .await?;
            revoked_previous = res.rows_affected() > 0;
        }

        let label = format!("초대 요청 #{}", r.id);
        let decided_by = r.decided_by.unwrap_or(1);
        let hash = new_code_hash.unwrap_or_default();
        let invite_id: i64 = sqlx::query_scalar(
            "INSERT INTO member_invites (code_hash, label, team_id, created_by, expires_at, max_uses) \
             VALUES ($1, $2, $3, $4, now() + interval '7 days', 1) \
             RETURNING id",
        )
        .bind(hash)
        .bind(&label)
        .bind(r.team_id)
        .bind(decided_by)
        .fetch_one(&mut *tx)
        .await?;

        sqlx::query(
            "UPDATE invite_requests SET invite_id = $1, issued_count = issued_count + 1 WHERE id = $2 AND status = 'approved'",
        )
        .bind(invite_id)
        .bind(r.id)
        .execute(&mut *tx)
        .await?;

        tx.commit().await?;
        Ok(InviteRequestStatusOutcome::Issued {
            request_id: r.id,
            invite_id,
            issued_count: r.issued_count + 1,
            revoked_previous,
            team_id: r.team_id,
        })
    }

    pub async fn list_invite_requests(&self) -> Result<(Vec<InviteRequestListRow>, i64), sqlx::Error> {
        let rows = sqlx::query_as::<_, InviteRequestListRow>(
            "SELECT r.id, r.name, r.org, r.reason, r.status, r.created_at, r.decided_at, r.team_id, t.name AS team_name, \
                    r.decision_note, r.issued_count, u.username AS decided_by_name, \
                    COALESCE(i.used_count >= i.max_uses, false) AS joined \
             FROM invite_requests r \
             LEFT JOIN teams t ON t.id = r.team_id \
             LEFT JOIN users u ON u.id = r.decided_by \
             LEFT JOIN member_invites i ON i.id = r.invite_id \
             ORDER BY (r.status = 'open') DESC, r.id DESC \
             LIMIT 100",
        )
        .fetch_all(&self.pool)
        .await?;
        let open: i64 =
            sqlx::query_scalar("SELECT count(*) FROM invite_requests WHERE status = 'open'")
                .fetch_one(&self.pool)
                .await?;
        Ok((rows, open))
    }

    pub async fn decide_invite_request_tx(
        &self,
        id: i64,
        approve: bool,
        team_id: Option<i64>,
        note: Option<&str>,
        admin_id: i64,
    ) -> Result<DecideInviteRequestOutcome, sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        let current: Option<String> =
            sqlx::query_scalar("SELECT status FROM invite_requests WHERE id = $1 FOR UPDATE")
                .bind(id)
                .fetch_optional(&mut *tx)
                .await?;
        let Some(cur_status) = current else {
            tx.rollback().await?;
            return Ok(DecideInviteRequestOutcome::NotFound);
        };
        if cur_status != "open" {
            tx.rollback().await?;
            return Ok(DecideInviteRequestOutcome::AlreadyDecided);
        }
        let next_status = if approve { "approved" } else { "rejected" };
        sqlx::query(
            "UPDATE invite_requests SET status = $1, team_id = $2, decided_by = $3, decision_note = $4, decided_at = now() \
             WHERE id = $5 AND status = 'open'",
        )
        .bind(next_status)
        .bind(team_id)
        .bind(admin_id)
        .bind(note)
        .bind(id)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(DecideInviteRequestOutcome::Decided {
            status: next_status.to_string(),
        })
    }

    // ─── Product Spaces ──────────────────────────────────────────────────────

    pub async fn list_my_product_spaces(&self, user_id: i64) -> Result<Vec<ProductSpaceRow>, sqlx::Error> {
        sqlx::query_as::<_, ProductSpaceRow>(
            "SELECT s.id, s.name, s.kind, s.status, s.created_by, s.created_at, s.updated_at, \
                    m.role, m.active AS member_active \
             FROM product_spaces s \
             JOIN product_space_members m ON m.space_id = s.id AND m.user_id = $1 AND m.active = true \
             ORDER BY s.updated_at DESC, s.id \
             LIMIT 100",
        )
        .bind(user_id)
        .fetch_all(&self.pool)
        .await
    }

    pub async fn find_product_space_for_user(
        &self,
        space_id: Uuid,
        user_id: i64,
    ) -> Result<Option<ProductSpaceRow>, sqlx::Error> {
        sqlx::query_as::<_, ProductSpaceRow>(
            "SELECT s.id, s.name, s.kind, s.status, s.created_by, s.created_at, s.updated_at, \
                    m.role, m.active AS member_active \
             FROM product_spaces s \
             JOIN product_space_members m ON m.space_id = s.id AND m.user_id = $2 AND m.active = true \
             WHERE s.id = $1",
        )
        .bind(space_id)
        .bind(user_id)
        .fetch_optional(&self.pool)
        .await
    }

    pub async fn create_product_space_tx(
        &self,
        user_id: i64,
        name: &str,
        kind: &str,
    ) -> Result<Result<ProductSpaceRow, ProductSpaceError>, sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        sqlx::query("SELECT id FROM users WHERE id = $1 FOR UPDATE")
            .bind(user_id)
            .execute(&mut *tx)
            .await?;
        let count: i64 =
            sqlx::query_scalar("SELECT count(*) FROM product_spaces WHERE created_by = $1")
                .bind(user_id)
                .fetch_one(&mut *tx)
                .await?;
        if count >= 50 {
            tx.rollback().await?;
            return Ok(Err(ProductSpaceError::TooMany("")));
        }
        let sid: Uuid = sqlx::query_scalar(
            "INSERT INTO product_spaces (name, kind, created_by) VALUES ($1, $2, $3) RETURNING id",
        )
        .bind(name)
        .bind(kind)
        .bind(user_id)
        .fetch_one(&mut *tx)
        .await?;
        sqlx::query(
            "INSERT INTO product_space_members (space_id, user_id, role) VALUES ($1, $2, 'owner')",
        )
        .bind(sid)
        .bind(user_id)
        .execute(&mut *tx)
        .await?;
        let row = sqlx::query_as::<_, ProductSpaceRow>(
            "SELECT s.id, s.name, s.kind, s.status, s.created_by, s.created_at, s.updated_at, \
                    m.role, m.active AS member_active \
             FROM product_spaces s \
             JOIN product_space_members m ON m.space_id = s.id AND m.user_id = $2 AND m.active = true \
             WHERE s.id = $1",
        )
        .bind(sid)
        .bind(user_id)
        .fetch_one(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(Ok(row))
    }

    pub async fn update_product_space_tx(
        &self,
        space_id: Uuid,
        user_id: i64,
        user_role: &str,
        acting: bool,
        new_name: Option<&str>,
        new_status: Option<&str>,
    ) -> Result<Result<ProductSpaceRow, ProductSpaceError>, sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        let locked: Option<Uuid> =
            sqlx::query_scalar("SELECT id FROM product_spaces WHERE id = $1 FOR UPDATE")
                .bind(space_id)
                .fetch_optional(&mut *tx)
                .await?;
        if locked.is_none() {
            tx.rollback().await?;
            return Ok(Err(ProductSpaceError::NotFound));
        }
        let row = sqlx::query_as::<_, ProductSpaceRow>(
            "SELECT s.id, s.name, s.kind, s.status, s.created_by, s.created_at, s.updated_at, \
                    m.role, m.active AS member_active \
             FROM product_spaces s \
             JOIN product_space_members m ON m.space_id = s.id AND m.user_id = $2 AND m.active = true \
             WHERE s.id = $1",
        )
        .bind(space_id)
        .bind(user_id)
        .fetch_optional(&mut *tx)
        .await?;
        let Some(s) = row else {
            tx.rollback().await?;
            return Ok(Err(ProductSpaceError::NotFound));
        };
        if new_status.is_some() {
            if !moa_core::authz::product_authz::owner(user_role, acting, s.member_active, &s.role) {
                tx.rollback().await?;
                return Ok(Err(ProductSpaceError::Forbidden));
            }
        } else if !moa_core::authz::product_authz::manage(
            user_role,
            acting,
            &s.status,
            s.member_active,
            &s.role,
        ) {
            tx.rollback().await?;
            return Ok(Err(ProductSpaceError::Forbidden));
        }
        if new_name.is_some() && s.status == "archived" {
            tx.rollback().await?;
            return Ok(Err(ProductSpaceError::Forbidden));
        }
        let final_name = new_name.unwrap_or(&s.name);
        let final_status = new_status.unwrap_or(&s.status);
        sqlx::query(
            "UPDATE product_spaces SET name = $1, status = $2, updated_at = now() WHERE id = $3",
        )
        .bind(final_name)
        .bind(final_status)
        .bind(space_id)
        .execute(&mut *tx)
        .await?;
        let updated = sqlx::query_as::<_, ProductSpaceRow>(
            "SELECT s.id, s.name, s.kind, s.status, s.created_by, s.created_at, s.updated_at, \
                    m.role, m.active AS member_active \
             FROM product_spaces s \
             JOIN product_space_members m ON m.space_id = s.id AND m.user_id = $2 AND m.active = true \
             WHERE s.id = $1",
        )
        .bind(space_id)
        .bind(user_id)
        .fetch_one(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(Ok(updated))
    }

    pub async fn list_space_members(&self, space_id: Uuid) -> Result<Vec<ProductSpaceMemberRow>, sqlx::Error> {
        sqlx::query_as::<_, ProductSpaceMemberRow>(
            "SELECT m.user_id, m.role, u.username, u.display_name \
             FROM product_space_members m \
             JOIN users u ON u.id = m.user_id \
             WHERE m.space_id = $1 AND m.active = true AND u.is_active = true \
             ORDER BY m.joined_at, m.user_id \
             LIMIT 500",
        )
        .bind(space_id)
        .fetch_all(&self.pool)
        .await
    }

    pub async fn change_space_member_tx(
        &self,
        space_id: Uuid,
        actor_id: i64,
        actor_global_role: &str,
        acting: bool,
        target_uid: i64,
        new_role: Option<&str>,
    ) -> Result<Result<(String, String), ProductSpaceError>, sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        let locked: Option<Uuid> =
            sqlx::query_scalar("SELECT id FROM product_spaces WHERE id = $1 FOR UPDATE")
                .bind(space_id)
                .fetch_optional(&mut *tx)
                .await?;
        if locked.is_none() {
            tx.rollback().await?;
            return Ok(Err(ProductSpaceError::NotFound));
        }
        let s: Option<ProductSpaceRow> = sqlx::query_as(
            "SELECT s.id, s.name, s.kind, s.status, s.created_by, s.created_at, s.updated_at, \
                    m.role, m.active AS member_active \
             FROM product_spaces s \
             JOIN product_space_members m ON m.space_id = s.id AND m.user_id = $2 AND m.active = true \
             WHERE s.id = $1",
        )
        .bind(space_id)
        .bind(actor_id)
        .fetch_optional(&mut *tx)
        .await?;
        let Some(s) = s else {
            tx.rollback().await?;
            return Ok(Err(ProductSpaceError::NotFound));
        };
        let target_role: Option<String> = sqlx::query_scalar(
            "SELECT role FROM product_space_members WHERE space_id = $1 AND user_id = $2 AND active = true",
        )
        .bind(space_id)
        .bind(target_uid)
        .fetch_optional(&mut *tx)
        .await?;
        let Some(old_role) = target_role else {
            tx.rollback().await?;
            return Ok(Err(ProductSpaceError::NotFound));
        };

        if let Some(nr) = new_role {
            if !moa_core::authz::product_authz::change_member(
                actor_global_role,
                acting,
                &s.status,
                s.member_active,
                &s.role,
                &old_role,
                nr,
            ) {
                tx.rollback().await?;
                return Ok(Err(ProductSpaceError::Forbidden));
            }
        } else {
            let is_self = target_uid == actor_id;
            let is_mgr = moa_core::authz::product_authz::manage(
                actor_global_role,
                acting,
                &s.status,
                s.member_active,
                &s.role,
            );
            let is_own =
                moa_core::authz::product_authz::owner(actor_global_role, acting, s.member_active, &s.role);
            if !is_self && !is_mgr && !is_own {
                tx.rollback().await?;
                return Ok(Err(ProductSpaceError::Forbidden));
            }
            if !is_self && old_role == "owner" && s.role != "owner" {
                tx.rollback().await?;
                return Ok(Err(ProductSpaceError::Forbidden));
            }
            if !is_self && old_role == "admin" && s.role == "admin" {
                tx.rollback().await?;
                return Ok(Err(ProductSpaceError::Forbidden));
            }
        }

        if old_role == "owner" && new_role != Some("owner") {
            let owners: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM product_space_members WHERE space_id = $1 AND active = true AND role = 'owner'",
            )
            .bind(space_id)
            .fetch_one(&mut *tx)
            .await?;
            if owners <= 1 {
                tx.rollback().await?;
                return Ok(Err(ProductSpaceError::Conflict("last_owner")));
            }
        }

        if let Some(nr) = new_role {
            sqlx::query("UPDATE product_space_members SET role = $1 WHERE space_id = $2 AND user_id = $3")
                .bind(nr)
                .bind(space_id)
                .bind(target_uid)
                .execute(&mut *tx)
                .await?;
        } else {
            sqlx::query(
                "UPDATE product_space_members SET active = false WHERE space_id = $1 AND user_id = $2",
            )
            .bind(space_id)
            .bind(target_uid)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(Ok((
            old_role,
            new_role.unwrap_or("removed").to_string(),
        )))
    }

    pub async fn transfer_space_owner_tx(
        &self,
        space_id: Uuid,
        actor_id: i64,
        actor_global_role: &str,
        acting: bool,
        target_uid: i64,
    ) -> Result<Result<ProductSpaceRow, ProductSpaceError>, sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        let locked: Option<Uuid> =
            sqlx::query_scalar("SELECT id FROM product_spaces WHERE id = $1 FOR UPDATE")
                .bind(space_id)
                .fetch_optional(&mut *tx)
                .await?;
        if locked.is_none() {
            tx.rollback().await?;
            return Ok(Err(ProductSpaceError::NotFound));
        }
        let s: Option<ProductSpaceRow> = sqlx::query_as(
            "SELECT s.id, s.name, s.kind, s.status, s.created_by, s.created_at, s.updated_at, \
                    m.role, m.active AS member_active \
             FROM product_spaces s \
             JOIN product_space_members m ON m.space_id = s.id AND m.user_id = $2 AND m.active = true \
             WHERE s.id = $1",
        )
        .bind(space_id)
        .bind(actor_id)
        .fetch_optional(&mut *tx)
        .await?;
        let Some(s) = s else {
            tx.rollback().await?;
            return Ok(Err(ProductSpaceError::NotFound));
        };
        if !moa_core::authz::product_authz::owner(actor_global_role, acting, s.member_active, &s.role)
            || s.status != "active"
        {
            tx.rollback().await?;
            return Ok(Err(ProductSpaceError::Forbidden));
        }
        let target_role: Option<String> = sqlx::query_scalar(
            "SELECT u.role \
             FROM product_space_members m \
             JOIN users u ON u.id = m.user_id \
             WHERE m.space_id = $1 AND m.user_id = $2 AND m.active = true AND u.is_active = true",
        )
        .bind(space_id)
        .bind(target_uid)
        .fetch_optional(&mut *tx)
        .await?;
        if !target_role.is_some_and(|r| can_community_write(&r)) || target_uid == actor_id {
            tx.rollback().await?;
            return Ok(Err(ProductSpaceError::BadRequest("")));
        }
        sqlx::query(
            "UPDATE product_space_members SET role = 'owner' WHERE space_id = $1 AND user_id = $2",
        )
        .bind(space_id)
        .bind(target_uid)
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "UPDATE product_space_members SET role = 'admin' WHERE space_id = $1 AND user_id = $2",
        )
        .bind(space_id)
        .bind(actor_id)
        .execute(&mut *tx)
        .await?;
        let updated = sqlx::query_as::<_, ProductSpaceRow>(
            "SELECT s.id, s.name, s.kind, s.status, s.created_by, s.created_at, s.updated_at, \
                    m.role, m.active AS member_active \
             FROM product_spaces s \
             JOIN product_space_members m ON m.space_id = s.id AND m.user_id = $2 AND m.active = true \
             WHERE s.id = $1",
        )
        .bind(space_id)
        .bind(actor_id)
        .fetch_one(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(Ok(updated))
    }

    pub async fn list_space_invites(&self, space_id: Uuid) -> Result<Vec<ProductSpaceInviteRow>, sqlx::Error> {
        sqlx::query_as::<_, ProductSpaceInviteRow>(
            "SELECT id, role, expires_at, max_uses, uses, revoked_at, created_at \
             FROM product_space_invites \
             WHERE space_id = $1 \
             ORDER BY created_at DESC \
             LIMIT 100",
        )
        .bind(space_id)
        .fetch_all(&self.pool)
        .await
    }

    pub async fn create_space_invite_tx(
        &self,
        space_id: Uuid,
        actor_id: i64,
        actor_global_role: &str,
        acting: bool,
        invite_role: &str,
        hours: i32,
        max_uses: i32,
        token_hash: &str,
    ) -> Result<Result<ProductSpaceInviteCreatedRow, ProductSpaceError>, sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        let locked: Option<Uuid> =
            sqlx::query_scalar("SELECT id FROM product_spaces WHERE id = $1 FOR UPDATE")
                .bind(space_id)
                .fetch_optional(&mut *tx)
                .await?;
        if locked.is_none() {
            tx.rollback().await?;
            return Ok(Err(ProductSpaceError::NotFound));
        }
        let s: Option<ProductSpaceRow> = sqlx::query_as(
            "SELECT s.id, s.name, s.kind, s.status, s.created_by, s.created_at, s.updated_at, \
                    m.role, m.active AS member_active \
             FROM product_spaces s \
             JOIN product_space_members m ON m.space_id = s.id AND m.user_id = $2 AND m.active = true \
             WHERE s.id = $1",
        )
        .bind(space_id)
        .bind(actor_id)
        .fetch_optional(&mut *tx)
        .await?;
        let Some(s) = s else {
            tx.rollback().await?;
            return Ok(Err(ProductSpaceError::NotFound));
        };
        if !moa_core::authz::product_authz::invite(
            actor_global_role,
            acting,
            &s.status,
            s.member_active,
            &s.role,
            invite_role,
        ) {
            tx.rollback().await?;
            return Ok(Err(ProductSpaceError::Forbidden));
        }
        let cnt: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM product_space_invites \
             WHERE space_id = $1 AND revoked_at IS NULL AND expires_at > now() AND uses < max_uses",
        )
        .bind(space_id)
        .fetch_one(&mut *tx)
        .await?;
        if cnt >= 100 {
            tx.rollback().await?;
            return Ok(Err(ProductSpaceError::TooMany("")));
        }
        let inv: ProductSpaceInviteCreatedRow = sqlx::query_as(
            "INSERT INTO product_space_invites (space_id, token_hash, role, expires_at, max_uses, created_by) \
             VALUES ($1, $2, $3, now() + $4::integer * interval '1 hour', $5, $6) \
             RETURNING id, role, expires_at, max_uses, uses",
        )
        .bind(space_id)
        .bind(token_hash)
        .bind(invite_role)
        .bind(hours)
        .bind(max_uses)
        .bind(actor_id)
        .fetch_one(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(Ok(inv))
    }

    pub async fn revoke_space_invite_tx(
        &self,
        space_id: Uuid,
        invite_id: Uuid,
        actor_id: i64,
        actor_global_role: &str,
        acting: bool,
    ) -> Result<Result<(), ProductSpaceError>, sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        let locked: Option<Uuid> =
            sqlx::query_scalar("SELECT id FROM product_spaces WHERE id = $1 FOR UPDATE")
                .bind(space_id)
                .fetch_optional(&mut *tx)
                .await?;
        if locked.is_none() {
            tx.rollback().await?;
            return Ok(Err(ProductSpaceError::NotFound));
        }
        let s: Option<ProductSpaceRow> = sqlx::query_as(
            "SELECT s.id, s.name, s.kind, s.status, s.created_by, s.created_at, s.updated_at, \
                    m.role, m.active AS member_active \
             FROM product_spaces s \
             JOIN product_space_members m ON m.space_id = s.id AND m.user_id = $2 AND m.active = true \
             WHERE s.id = $1",
        )
        .bind(space_id)
        .bind(actor_id)
        .fetch_optional(&mut *tx)
        .await?;
        let Some(s) = s else {
            tx.rollback().await?;
            return Ok(Err(ProductSpaceError::NotFound));
        };
        if !moa_core::authz::product_authz::manage(
            actor_global_role,
            acting,
            &s.status,
            s.member_active,
            &s.role,
        ) {
            tx.rollback().await?;
            return Ok(Err(ProductSpaceError::Forbidden));
        }
        let res: Option<Uuid> = sqlx::query_scalar(
            "UPDATE product_space_invites SET revoked_at = COALESCE(revoked_at, now()) \
             WHERE space_id = $1 AND id = $2 RETURNING id",
        )
        .bind(space_id)
        .bind(invite_id)
        .fetch_optional(&mut *tx)
        .await?;
        if res.is_none() {
            tx.rollback().await?;
            return Ok(Err(ProductSpaceError::NotFound));
        }
        tx.commit().await?;
        Ok(Ok(()))
    }

    pub async fn join_space_by_token_tx(
        &self,
        token_hash: &str,
        joiner_id: i64,
    ) -> Result<Result<(ProductSpaceRow, Option<String>), ProductSpaceError>, sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        let sid_opt: Option<Uuid> = sqlx::query_scalar(
            "SELECT space_id FROM product_space_invites WHERE token_hash = $1",
        )
        .bind(token_hash)
        .fetch_optional(&mut *tx)
        .await?;
        let Some(sid) = sid_opt else {
            tx.rollback().await?;
            return Ok(Err(ProductSpaceError::NotFound));
        };
        let space_status: Option<String> = sqlx::query_scalar(
            "SELECT status FROM product_spaces WHERE id = $1 FOR UPDATE",
        )
        .bind(sid)
        .fetch_optional(&mut *tx)
        .await?;
        let inv: Option<(Uuid, String, i64)> = sqlx::query_as(
            "SELECT id, role, created_by FROM product_space_invites \
             WHERE token_hash = $1 AND revoked_at IS NULL AND expires_at > now() AND uses < max_uses \
             FOR UPDATE",
        )
        .bind(token_hash)
        .fetch_optional(&mut *tx)
        .await?;
        let (Some(status), Some((inv_id, inv_role, issuer_id))) = (space_status, inv) else {
            tx.rollback().await?;
            return Ok(Err(ProductSpaceError::NotFound));
        };
        if status != "active" {
            tx.rollback().await?;
            return Ok(Err(ProductSpaceError::NotFound));
        }
        let issuer: Option<(String, String, bool)> = sqlx::query_as(
            "SELECT u.role, m.role, m.active \
             FROM users u \
             JOIN product_space_members m ON m.user_id = u.id AND m.space_id = $1 AND m.active = true \
             WHERE u.id = $2 AND u.is_active = true",
        )
        .bind(sid)
        .bind(issuer_id)
        .fetch_optional(&mut *tx)
        .await?;
        let Some((iss_global, iss_space, iss_active)) = issuer else {
            tx.rollback().await?;
            return Ok(Err(ProductSpaceError::NotFound));
        };
        if !moa_core::authz::product_authz::invite(
            &iss_global,
            false,
            &status,
            iss_active,
            &iss_space,
            &inv_role,
        ) {
            tx.rollback().await?;
            return Ok(Err(ProductSpaceError::NotFound));
        }

        let existing: Option<bool> = sqlx::query_scalar(
            "SELECT active FROM product_space_members WHERE space_id = $1 AND user_id = $2",
        )
        .bind(sid)
        .bind(joiner_id)
        .fetch_optional(&mut *tx)
        .await?;
        if existing == Some(true) {
            let row = sqlx::query_as::<_, ProductSpaceRow>(
                "SELECT s.id, s.name, s.kind, s.status, s.created_by, s.created_at, s.updated_at, \
                        m.role, m.active AS member_active \
                 FROM product_spaces s \
                 JOIN product_space_members m ON m.space_id = s.id AND m.user_id = $2 AND m.active = true \
                 WHERE s.id = $1",
            )
            .bind(sid)
            .bind(joiner_id)
            .fetch_one(&mut *tx)
            .await?;
            tx.commit().await?;
            return Ok(Ok((row, None)));
        }

        let count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM product_space_members WHERE space_id = $1 AND active = true",
        )
        .bind(sid)
        .fetch_one(&mut *tx)
        .await?;
        if count >= 500 {
            tx.rollback().await?;
            return Ok(Err(ProductSpaceError::TooMany("")));
        }
        sqlx::query(
            "INSERT INTO product_space_members (space_id, user_id, role) \
             VALUES ($1, $2, $3) \
             ON CONFLICT (space_id, user_id) DO UPDATE SET role = EXCLUDED.role, active = true, joined_at = now()",
        )
        .bind(sid)
        .bind(joiner_id)
        .bind(&inv_role)
        .execute(&mut *tx)
        .await?;
        sqlx::query("UPDATE product_space_invites SET uses = uses + 1 WHERE id = $1")
            .bind(inv_id)
            .execute(&mut *tx)
            .await?;
        let row = sqlx::query_as::<_, ProductSpaceRow>(
            "SELECT s.id, s.name, s.kind, s.status, s.created_by, s.created_at, s.updated_at, \
                    m.role, m.active AS member_active \
             FROM product_spaces s \
             JOIN product_space_members m ON m.space_id = s.id AND m.user_id = $2 AND m.active = true \
             WHERE s.id = $1",
        )
        .bind(sid)
        .bind(joiner_id)
        .fetch_one(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(Ok((row, Some(inv_role))))
    }

    pub async fn get_dashboard_raw(&self, space_id: Option<Uuid>, user_id: i64) -> Result<Option<(Value, i32)>, sqlx::Error> {
        match space_id {
            None => {
                sqlx::query_as("SELECT layout, revision FROM product_personal_dashboards WHERE user_id = $1")
                    .bind(user_id)
                    .fetch_optional(&self.pool)
                    .await
            }
            Some(sid) => {
                sqlx::query_as("SELECT layout, revision FROM product_space_dashboards WHERE space_id = $1")
                    .bind(sid)
                    .fetch_optional(&self.pool)
                    .await
            }
        }
    }

    pub async fn list_active_spaces_two(&self, user_id: i64) -> Result<Vec<(Uuid, String)>, sqlx::Error> {
        sqlx::query_as(
            "SELECT s.id, s.kind FROM product_spaces s \
             JOIN product_space_members m ON m.space_id = s.id AND m.user_id = $1 AND m.active = true \
             WHERE s.status = 'active' \
             ORDER BY s.id LIMIT 2",
        )
        .bind(user_id)
        .fetch_all(&self.pool)
        .await
    }

    pub async fn save_dashboard_tx(
        &self,
        space_id: Option<Uuid>,
        user_id: i64,
        user_role: &str,
        acting: bool,
        expected_revision: i32,
        new_layout: Value,
    ) -> Result<Result<(Value, i32), ProductSpaceError>, sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        if let Some(sid) = space_id {
            let locked: Option<Uuid> =
                sqlx::query_scalar("SELECT id FROM product_spaces WHERE id = $1 FOR UPDATE")
                    .bind(sid)
                    .fetch_optional(&mut *tx)
                    .await?;
            if locked.is_none() {
                tx.rollback().await?;
                return Ok(Err(ProductSpaceError::NotFound));
            }
            let s: Option<ProductSpaceRow> = sqlx::query_as(
                "SELECT s.id, s.name, s.kind, s.status, s.created_by, s.created_at, s.updated_at, \
                        m.role, m.active AS member_active \
                 FROM product_spaces s \
                 JOIN product_space_members m ON m.space_id = s.id AND m.user_id = $2 AND m.active = true \
                 WHERE s.id = $1",
            )
            .bind(sid)
            .bind(user_id)
            .fetch_optional(&mut *tx)
            .await?;
            let Some(s) = s else {
                tx.rollback().await?;
                return Ok(Err(ProductSpaceError::NotFound));
            };
            if !moa_core::authz::product_authz::edit_home(
                user_role,
                acting,
                &s.status,
                s.member_active,
                &s.role,
            ) {
                tx.rollback().await?;
                return Ok(Err(ProductSpaceError::Forbidden));
            }
        } else {
            sqlx::query("SELECT id FROM users WHERE id = $1 FOR UPDATE")
                .bind(user_id)
                .execute(&mut *tx)
                .await?;
        }

        let current: Option<(Value, i32)> = match space_id {
            None => {
                sqlx::query_as("SELECT layout, revision FROM product_personal_dashboards WHERE user_id = $1")
                    .bind(user_id)
                    .fetch_optional(&mut *tx)
                    .await?
            }
            Some(sid) => {
                sqlx::query_as("SELECT layout, revision FROM product_space_dashboards WHERE space_id = $1")
                    .bind(sid)
                    .fetch_optional(&mut *tx)
                    .await?
            }
        };
        let cur_rev = current.as_ref().map(|c| c.1).unwrap_or(0);
        if cur_rev != expected_revision {
            tx.rollback().await?;
            return Ok(Err(ProductSpaceError::Conflict("revision_conflict")));
        }

        let mut layout_to_save = new_layout;
        if space_id.is_none() {
            if let Some((ref cur_val, _)) = current {
                if cur_val.get("version").and_then(Value::as_i64) == Some(3)
                    && cur_val.get("shortcuts").is_some()
                {
                    if layout_to_save.get("version").and_then(Value::as_i64) != Some(3) {
                        tx.rollback().await?;
                        return Ok(Err(ProductSpaceError::Conflict("layout_version_conflict")));
                    }
                    if layout_to_save.get("shortcuts").is_none() {
                        if let Some(obj) = layout_to_save.as_object_mut() {
                            obj.insert("shortcuts".to_string(), cur_val["shortcuts"].clone());
                        }
                    }
                }
            }
        }

        let saved: (Value, i32) = match space_id {
            None => {
                sqlx::query_as(
                    "INSERT INTO product_personal_dashboards (user_id, layout) VALUES ($1, $2) \
                     ON CONFLICT (user_id) DO UPDATE SET layout = EXCLUDED.layout, revision = product_personal_dashboards.revision + 1, updated_at = now() \
                     RETURNING layout, revision",
                )
                .bind(user_id)
                .bind(&layout_to_save)
                .fetch_one(&mut *tx)
                .await?
            }
            Some(sid) => {
                sqlx::query_as(
                    "INSERT INTO product_space_dashboards (space_id, layout, updated_by) VALUES ($1, $2, $3) \
                     ON CONFLICT (space_id) DO UPDATE SET layout = EXCLUDED.layout, revision = product_space_dashboards.revision + 1, updated_by = EXCLUDED.updated_by, updated_at = now() \
                     RETURNING layout, revision",
                )
                .bind(sid)
                .bind(&layout_to_save)
                .bind(user_id)
                .fetch_one(&mut *tx)
                .await?
            }
        };
        tx.commit().await?;
        Ok(Ok(saved))
    }

    pub async fn visible_space_items(
        &self,
        user_id: i64,
        role: &str,
        team_id: Option<i64>,
        perms: &[PermissionSpec],
        space_id: Option<Uuid>,
        kind: Option<&str>,
        item_id: Option<Uuid>,
        limit: i64,
    ) -> Result<Vec<ProductSpaceItemRow>, sqlx::Error> {
        let vis = self.file_visibility_params(user_id, role, team_id, perms).await;
        sqlx::query_as::<_, ProductSpaceItemRow>(
            "SELECT i.id, i.space_id, s.name AS space_name, s.status AS space_status, \
                    m.role, m.active AS member_active, \
                    i.kind, i.title, i.body, i.status, i.assignee_id, i.due_at, i.starts_at, i.ends_at, \
                    i.file_id, i.revision, i.created_by, i.created_at, i.updated_at \
             FROM product_space_items i \
             JOIN product_spaces s ON s.id = i.space_id \
             JOIN product_space_members m ON m.space_id = i.space_id AND m.user_id = $1 AND m.active = true \
             LEFT JOIN files f ON f.public_id = i.file_id AND f.deleted_at IS NULL \
             WHERE i.deleted_at IS NULL \
               AND (i.kind <> 'file' OR (f.public_id IS NOT NULL AND ( \
                   (f.access_level = 'public' AND $2) \
                   OR (f.access_level = 'internal' AND $3) \
                   OR (f.access_level = 'team' AND $4 AND ($5 OR f.team_id IS NOT DISTINCT FROM $6)) \
                   OR (f.access_level = 'admin-only' AND $7) \
                   OR (f.access_level = 'private' AND f.id = ANY($8::bigint[])) \
               ))) \
               AND ($9::uuid IS NOT NULL OR s.status = 'active') \
               AND ($9::uuid IS NULL OR i.space_id = $9::uuid) \
               AND ($10::text IS NULL OR i.kind = $10::text) \
               AND ($11::uuid IS NULL OR i.id = $11::uuid) \
             ORDER BY i.updated_at DESC, i.id \
             LIMIT $12",
        )
        .bind(user_id)
        .bind(vis.allow_public)
        .bind(vis.allow_internal)
        .bind(vis.allow_team)
        .bind(vis.is_admin)
        .bind(vis.user_team_id)
        .bind(vis.allow_admin_only)
        .bind(&vis.priv_ids)
        .bind(space_id)
        .bind(kind)
        .bind(item_id)
        .bind(limit)
        .fetch_all(&self.pool)
        .await
    }

    pub async fn dashboard_space_items(
        &self,
        user_id: i64,
        role: &str,
        team_id: Option<i64>,
        perms: &[PermissionSpec],
        space_id: Uuid,
        kind: &str,
        assignee: &str,
        now_ts: DateTime<Utc>,
        day_start: DateTime<Utc>,
        limit: i64,
    ) -> Result<Vec<ProductSpaceItemRow>, sqlx::Error> {
        let vis = self.file_visibility_params(user_id, role, team_id, perms).await;
        sqlx::query_as::<_, ProductSpaceItemRow>(
            "SELECT i.id, i.space_id, s.name AS space_name, s.status AS space_status, \
                    m.role, m.active AS member_active, \
                    i.kind, i.title, i.body, i.status, i.assignee_id, i.due_at, i.starts_at, i.ends_at, \
                    i.file_id, i.revision, i.created_by, i.created_at, i.updated_at \
             FROM product_space_items i \
             JOIN product_spaces s ON s.id = i.space_id \
             JOIN product_space_members m ON m.space_id = i.space_id AND m.user_id = $1 AND m.active = true \
             LEFT JOIN files f ON f.public_id = i.file_id AND f.deleted_at IS NULL \
             WHERE i.space_id = $9 AND i.kind = $10 AND i.deleted_at IS NULL \
               AND (i.kind <> 'file' OR (f.public_id IS NOT NULL AND ( \
                   (f.access_level = 'public' AND $2) \
                   OR (f.access_level = 'internal' AND $3) \
                   OR (f.access_level = 'team' AND $4 AND ($5 OR f.team_id IS NOT DISTINCT FROM $6)) \
                   OR (f.access_level = 'admin-only' AND $7) \
                   OR (f.access_level = 'private' AND f.id = ANY($8::bigint[])) \
               ))) \
               AND (i.kind <> 'task' OR i.status <> 'done') \
               AND ($11 = 'all' OR i.assignee_id = $1) \
               AND (i.kind <> 'event' \
                    OR (i.ends_at IS NOT NULL AND i.ends_at > $12) \
                    OR (i.ends_at IS NULL AND i.starts_at >= $13)) \
             ORDER BY CASE WHEN i.kind = 'event' AND i.ends_at IS NOT NULL AND i.starts_at <= $12 THEN 0 ELSE 1 END, \
                      CASE WHEN i.kind = 'event' THEN i.starts_at END ASC NULLS LAST, \
                      CASE WHEN i.kind = 'task' THEN i.due_at END ASC NULLS LAST, \
                      i.updated_at DESC, i.id \
             LIMIT $14",
        )
        .bind(user_id)
        .bind(vis.allow_public)
        .bind(vis.allow_internal)
        .bind(vis.allow_team)
        .bind(vis.is_admin)
        .bind(vis.user_team_id)
        .bind(vis.allow_admin_only)
        .bind(&vis.priv_ids)
        .bind(space_id)
        .bind(kind)
        .bind(assignee)
        .bind(now_ts)
        .bind(day_start)
        .bind(limit)
        .fetch_all(&self.pool)
        .await
    }

    pub async fn create_space_item_tx(
        &self,
        space_id: Uuid,
        actor_id: i64,
        actor_role: &str,
        acting: bool,
        kind: &str,
        title: &str,
        body: &str,
        status: &str,
        assignee_id: Option<i64>,
        due_at: Option<DateTime<Utc>>,
        starts_at: Option<DateTime<Utc>>,
        ends_at: Option<DateTime<Utc>>,
        file_id: Option<Uuid>,
        perms: &[PermissionSpec],
        actor_team_id: Option<i64>,
    ) -> Result<Result<ProductSpaceItemRow, ProductSpaceError>, sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        let locked: Option<Uuid> =
            sqlx::query_scalar("SELECT id FROM product_spaces WHERE id = $1 FOR UPDATE")
                .bind(space_id)
                .fetch_optional(&mut *tx)
                .await?;
        if locked.is_none() {
            tx.rollback().await?;
            return Ok(Err(ProductSpaceError::NotFound));
        }
        let s: Option<ProductSpaceRow> = sqlx::query_as(
            "SELECT s.id, s.name, s.kind, s.status, s.created_by, s.created_at, s.updated_at, \
                    m.role, m.active AS member_active \
             FROM product_spaces s \
             JOIN product_space_members m ON m.space_id = s.id AND m.user_id = $2 AND m.active = true \
             WHERE s.id = $1",
        )
        .bind(space_id)
        .bind(actor_id)
        .fetch_optional(&mut *tx)
        .await?;
        let Some(s) = s else {
            tx.rollback().await?;
            return Ok(Err(ProductSpaceError::NotFound));
        };
        if !moa_core::authz::product_authz::create_item(
            actor_role,
            acting,
            &s.status,
            s.member_active,
            &s.role,
            kind,
        ) {
            tx.rollback().await?;
            return Ok(Err(ProductSpaceError::Forbidden));
        }
        if let Some(aid) = assignee_id {
            let role_opt: Option<String> = sqlx::query_scalar(
                "SELECT u.role FROM product_space_members m JOIN users u ON u.id = m.user_id \
                 WHERE m.space_id = $1 AND m.user_id = $2 AND m.active = true AND m.role <> 'viewer' AND u.is_active = true",
            )
            .bind(space_id)
            .bind(aid)
            .fetch_optional(&mut *tx)
            .await?;
            if !role_opt.is_some_and(|r| can_community_write(&r)) {
                tx.rollback().await?;
                return Ok(Err(ProductSpaceError::BadRequest("")));
            }
        }
        if kind == "file" {
            let Some(fid) = file_id else {
                tx.rollback().await?;
                return Ok(Err(ProductSpaceError::BadRequest("")));
            };
            let f_opt = self.find_file_by_public_id(fid, false).await?;
            let Some(f) = f_opt else {
                tx.rollback().await?;
                return Ok(Err(ProductSpaceError::NotFound));
            };
            let readable = if f.access_level == "private" {
                self.private_reach(actor_id, "file", f.id).await?.is_some()
            } else {
                moa_core::authz::can_read_item(
                    actor_role,
                    actor_id,
                    actor_team_id,
                    perms,
                    &f.access_level,
                    f.team_id,
                    f.uploaded_by,
                )
            };
            if !readable {
                tx.rollback().await?;
                return Ok(Err(ProductSpaceError::NotFound));
            }
        }
        let count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM product_space_items WHERE space_id = $1 AND deleted_at IS NULL",
        )
        .bind(space_id)
        .fetch_one(&mut *tx)
        .await?;
        if count >= 10000 {
            tx.rollback().await?;
            return Ok(Err(ProductSpaceError::TooMany("")));
        }
        let new_id: Uuid = sqlx::query_scalar(
            "INSERT INTO product_space_items (space_id, kind, title, body, status, assignee_id, due_at, starts_at, ends_at, file_id, created_by) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11) \
             RETURNING id",
        )
        .bind(space_id)
        .bind(kind)
        .bind(title)
        .bind(body)
        .bind(status)
        .bind(assignee_id)
        .bind(due_at)
        .bind(starts_at)
        .bind(ends_at)
        .bind(file_id)
        .bind(actor_id)
        .fetch_one(&mut *tx)
        .await?;
        tx.commit().await?;
        let mut rows = self
            .visible_space_items(
                actor_id,
                actor_role,
                actor_team_id,
                perms,
                Some(space_id),
                None,
                Some(new_id),
                1,
            )
            .await?;
        Ok(rows.pop().ok_or(ProductSpaceError::NotFound))
    }

    pub async fn update_or_delete_space_item_tx(
        &self,
        space_id: Uuid,
        item_id: Uuid,
        actor_id: i64,
        actor_role: &str,
        acting: bool,
        actor_team_id: Option<i64>,
        perms: &[PermissionSpec],
        delete: bool,
        expected_revision: Option<i32>,
        title: Option<&str>,
        body: Option<&str>,
        status: Option<&str>,
        assignee_id: Option<Option<i64>>,
        due_at: Option<Option<DateTime<Utc>>>,
        starts_at: Option<Option<DateTime<Utc>>>,
        ends_at: Option<Option<DateTime<Utc>>>,
        file_id: Option<Option<Uuid>>,
    ) -> Result<Result<Option<ProductSpaceItemRow>, ProductSpaceError>, sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        let locked: Option<Uuid> =
            sqlx::query_scalar("SELECT id FROM product_spaces WHERE id = $1 FOR UPDATE")
                .bind(space_id)
                .fetch_optional(&mut *tx)
                .await?;
        if locked.is_none() {
            tx.rollback().await?;
            return Ok(Err(ProductSpaceError::NotFound));
        }
        let s: Option<ProductSpaceRow> = sqlx::query_as(
            "SELECT s.id, s.name, s.kind, s.status, s.created_by, s.created_at, s.updated_at, \
                    m.role, m.active AS member_active \
             FROM product_spaces s \
             JOIN product_space_members m ON m.space_id = s.id AND m.user_id = $2 AND m.active = true \
             WHERE s.id = $1",
        )
        .bind(space_id)
        .bind(actor_id)
        .fetch_optional(&mut *tx)
        .await?;
        let Some(s) = s else {
            tx.rollback().await?;
            return Ok(Err(ProductSpaceError::NotFound));
        };
        let mut vis_rows = self
            .visible_space_items(
                actor_id,
                actor_role,
                actor_team_id,
                perms,
                Some(space_id),
                None,
                Some(item_id),
                1,
            )
            .await?;
        let Some(old) = vis_rows.pop() else {
            tx.rollback().await?;
            return Ok(Err(ProductSpaceError::NotFound));
        };
        if !moa_core::authz::product_authz::edit_item(
            actor_id,
            actor_role,
            acting,
            &s.status,
            s.member_active,
            &s.role,
            &old.kind,
            old.created_by,
        ) {
            tx.rollback().await?;
            return Ok(Err(ProductSpaceError::Forbidden));
        }
        if delete {
            sqlx::query(
                "UPDATE product_space_items SET deleted_at = now(), updated_at = now(), revision = revision + 1 \
                 WHERE id = $1 AND space_id = $2",
            )
            .bind(item_id)
            .bind(space_id)
            .execute(&mut *tx)
            .await?;
            tx.commit().await?;
            return Ok(Ok(None));
        }

        if expected_revision != Some(old.revision) {
            tx.rollback().await?;
            return Ok(Err(ProductSpaceError::Conflict("revision_conflict")));
        }

        let next_title = title.unwrap_or(&old.title);
        let next_body = body.unwrap_or(&old.body);
        let next_status = status.unwrap_or(&old.status);
        let next_assignee = assignee_id.unwrap_or(old.assignee_id);
        let next_due = due_at.unwrap_or(old.due_at);
        let next_starts = starts_at.unwrap_or(old.starts_at);
        let next_ends = ends_at.unwrap_or(old.ends_at);
        let next_file = file_id.unwrap_or(old.file_id);

        if next_ends.is_some()
            && (next_starts.is_none() || next_ends.unwrap() < next_starts.unwrap())
        {
            tx.rollback().await?;
            return Ok(Err(ProductSpaceError::BadRequest("")));
        }
        if old.kind == "event" && next_starts.is_none() {
            tx.rollback().await?;
            return Ok(Err(ProductSpaceError::BadRequest("")));
        }
        if next_assignee.is_some() && old.kind != "task" {
            tx.rollback().await?;
            return Ok(Err(ProductSpaceError::BadRequest("")));
        }
        if old.kind == "file" && next_file.is_none() || (old.kind != "file" && next_file.is_some()) {
            tx.rollback().await?;
            return Ok(Err(ProductSpaceError::BadRequest("")));
        }
        if let Some(aid) = next_assignee {
            let role_opt: Option<String> = sqlx::query_scalar(
                "SELECT u.role FROM product_space_members m JOIN users u ON u.id = m.user_id \
                 WHERE m.space_id = $1 AND m.user_id = $2 AND m.active = true AND m.role <> 'viewer' AND u.is_active = true",
            )
            .bind(space_id)
            .bind(aid)
            .fetch_optional(&mut *tx)
            .await?;
            if !role_opt.is_some_and(|r| can_community_write(&r)) {
                tx.rollback().await?;
                return Ok(Err(ProductSpaceError::BadRequest("")));
            }
        }
        if old.kind == "file" {
            if let Some(fid) = next_file {
                let Some(f) = self.find_file_by_public_id(fid, false).await? else {
                    tx.rollback().await?;
                    return Ok(Err(ProductSpaceError::NotFound));
                };
                let readable = if f.access_level == "private" {
                    self.private_reach(actor_id, "file", f.id).await?.is_some()
                } else {
                    moa_core::authz::can_read_item(
                        actor_role,
                        actor_id,
                        actor_team_id,
                        perms,
                        &f.access_level,
                        f.team_id,
                        f.uploaded_by,
                    )
                };
                if !readable {
                    tx.rollback().await?;
                    return Ok(Err(ProductSpaceError::NotFound));
                }
            }
        }

        sqlx::query(
            "UPDATE product_space_items \
             SET title = $1, body = $2, status = $3, assignee_id = $4, due_at = $5, \
                 starts_at = $6, ends_at = $7, file_id = $8, revision = revision + 1, updated_at = now() \
             WHERE id = $9 AND space_id = $10",
        )
        .bind(next_title)
        .bind(next_body)
        .bind(next_status)
        .bind(next_assignee)
        .bind(next_due)
        .bind(next_starts)
        .bind(next_ends)
        .bind(next_file)
        .bind(item_id)
        .bind(space_id)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;

        let mut rows = self
            .visible_space_items(
                actor_id,
                actor_role,
                actor_team_id,
                perms,
                Some(space_id),
                None,
                Some(item_id),
                1,
            )
            .await?;
        Ok(match rows.pop() {
            Some(row) => Ok(Some(row)),
            None => Err(ProductSpaceError::NotFound),
        })
    }

    // ─── Messenger / AI / Assist ─────────────────────────────────────────────

    pub async fn find_messenger_peer(
        &self,
        peer_id: i64,
    ) -> Result<Option<MessengerPeerRow>, sqlx::Error> {
        sqlx::query_as::<_, MessengerPeerRow>(
            "SELECT id, username, display_name, role, team_id \
             FROM users \
             WHERE id = $1 AND is_active AND (expires_at IS NULL OR expires_at > now())",
        )
        .bind(peer_id)
        .fetch_optional(&self.pool)
        .await
    }

    pub async fn list_messenger_people(
        &self,
        me_id: i64,
        like_pat: &str,
    ) -> Result<Vec<MessengerPersonRow>, sqlx::Error> {
        sqlx::query_as::<_, MessengerPersonRow>(
            "SELECT u.id, u.username, u.display_name, \
                    (SELECT count(*) FROM member_messages m WHERE m.sender_id = u.id AND m.recipient_id = $1 AND m.read_at IS NULL) AS unread, \
                    (SELECT max(m.id) FROM member_messages m WHERE (m.sender_id = u.id AND m.recipient_id = $1) OR (m.recipient_id = u.id AND m.sender_id = $1)) AS last_id \
             FROM users u \
             WHERE u.id <> $1 AND u.is_active AND u.role IN ('Admin', 'Manager', 'Employee') \
               AND (u.expires_at IS NULL OR u.expires_at > now()) \
               AND u.username NOT LIKE 'claude\\_%' AND u.username NOT LIKE 'qa\\_%' \
               AND (u.username ILIKE $2 ESCAPE '#' OR u.display_name ILIKE $2 ESCAPE '#') \
             ORDER BY last_id DESC NULLS LAST, u.display_name, u.username \
             LIMIT 100",
        )
        .bind(me_id)
        .bind(like_pat)
        .fetch_all(&self.pool)
        .await
    }

    pub async fn list_direct_messages(
        &self,
        me_id: i64,
        peer_id: i64,
        before_id: i64,
    ) -> Result<Vec<DirectMessageRow>, sqlx::Error> {
        sqlx::query_as::<_, DirectMessageRow>(
            "SELECT id, sender_id, body, sent_at, read_at, ai_attachment_id \
             FROM member_messages \
             WHERE ((sender_id = $1 AND recipient_id = $2) OR (sender_id = $2 AND recipient_id = $1)) \
               AND id < $3 \
             ORDER BY id DESC \
             LIMIT 60",
        )
        .bind(me_id)
        .bind(peer_id)
        .bind(before_id)
        .fetch_all(&self.pool)
        .await
    }

    pub async fn mark_direct_messages_read(
        &self,
        me_id: i64,
        peer_id: i64,
        through: i64,
    ) -> Result<(), sqlx::Error> {
        sqlx::query(
            "UPDATE member_messages SET read_at = now() \
             WHERE recipient_id = $1 AND sender_id = $2 AND id <= $3 AND read_at IS NULL",
        )
        .bind(me_id)
        .bind(peer_id)
        .bind(through)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn send_direct_message_tx(
        &self,
        me_id: i64,
        peer_id: i64,
        body_text: &str,
        attachment_id: Option<Uuid>,
        request_id: Uuid,
    ) -> Result<SendMessageOutcome, sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        sqlx::query("SELECT id FROM users WHERE id = $1 FOR NO KEY UPDATE")
            .bind(me_id)
            .execute(&mut *tx)
            .await?;

        let existing: Option<(i64, i64, String, Option<Uuid>)> = sqlx::query_as(
            "SELECT id, recipient_id, body, ai_attachment_id \
             FROM member_messages \
             WHERE sender_id = $1 AND request_id = $2",
        )
        .bind(me_id)
        .bind(request_id)
        .fetch_optional(&mut *tx)
        .await?;

        if let Some((eid, rec_id, old_body, old_att)) = existing {
            tx.commit().await?;
            if rec_id != peer_id || old_body != body_text || old_att != attachment_id {
                return Ok(SendMessageOutcome::Conflict("전송 내용을 확인하고 새로 보내 주세요."));
            }
            return Ok(SendMessageOutcome::IdempotentReplay { id: eid });
        }

        if let Some(att) = attachment_id {
            let found_att: Option<Uuid> = sqlx::query_scalar(
                "SELECT id FROM member_ai_assists \
                 WHERE id = $1 AND user_id = $2 AND peer_id = $3 \
                   AND action = 'image' AND state = 'complete' AND stored_name IS NOT NULL \
                 FOR UPDATE",
            )
            .bind(att)
            .bind(me_id)
            .bind(peer_id)
            .fetch_optional(&mut *tx)
            .await?;
            if found_att.is_none() {
                tx.rollback().await?;
                return Ok(SendMessageOutcome::AttachmentNotFound);
            }
            let prior: Option<(i64, String)> = sqlx::query_as(
                "SELECT id, body FROM member_messages \
                 WHERE ai_attachment_id = $1 AND sender_id = $2 AND recipient_id = $3",
            )
            .bind(att)
            .bind(me_id)
            .bind(peer_id)
            .fetch_optional(&mut *tx)
            .await?;
            if let Some((pid, pbody)) = prior {
                tx.commit().await?;
                if pbody != body_text {
                    return Ok(SendMessageOutcome::Conflict(
                        "이미 보낸 이미지입니다. 대화에서 전송 결과를 확인해 주세요.",
                    ));
                }
                return Ok(SendMessageOutcome::IdempotentReplay { id: pid });
            }
        }

        let hits = self.hit_member_rate_limit("message", &me_id.to_string()).await?;
        if hits > 30 {
            tx.rollback().await?;
            return Ok(SendMessageOutcome::RateLimited);
        }

        let msg_id: i64 = sqlx::query_scalar(
            "INSERT INTO member_messages (sender_id, recipient_id, body, ai_attachment_id, request_id) \
             VALUES ($1, $2, $3, $4, $5) \
             RETURNING id",
        )
        .bind(me_id)
        .bind(peer_id)
        .bind(body_text)
        .bind(attachment_id)
        .bind(request_id)
        .fetch_one(&mut *tx)
        .await?;

        tx.commit().await?;
        Ok(SendMessageOutcome::Sent { id: msg_id })
    }

    pub async fn get_member_ai_settings(&self) -> Result<Option<MemberAiSettingsRow>, sqlx::Error> {
        sqlx::query_as::<_, MemberAiSettingsRow>(
            "SELECT enabled, user_daily, site_daily, image_enabled, image_user_daily, image_site_daily \
             FROM member_ai_settings WHERE id = 1",
        )
        .fetch_optional(&self.pool)
        .await
    }

    pub async fn update_member_ai_settings_tx(
        &self,
        enabled: bool,
        user_daily: i32,
        site_daily: i32,
        image_opts: Option<(bool, i32, i32)>,
    ) -> Result<(), sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        sqlx::query("SELECT id FROM member_ai_settings WHERE id = 1 FOR UPDATE")
            .execute(&mut *tx)
            .await?;
        sqlx::query(
            "UPDATE member_ai_settings SET enabled = $1, user_daily = $2, site_daily = $3, updated_at = now() WHERE id = 1",
        )
        .bind(enabled)
        .bind(user_daily)
        .bind(site_daily)
        .execute(&mut *tx)
        .await?;
        if let Some((img_en, img_ud, img_sd)) = image_opts {
            sqlx::query(
                "UPDATE member_ai_settings SET image_enabled = $1, image_user_daily = $2, image_site_daily = $3 WHERE id = 1",
            )
            .bind(img_en)
            .bind(img_ud)
            .bind(img_sd)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    pub async fn member_ai_usage(&self, uid: i64) -> Result<MemberAiUsageRow, sqlx::Error> {
        sqlx::query_as::<_, MemberAiUsageRow>(
            "SELECT count(*) AS site_used, \
                    count(*) FILTER (WHERE user_id = $1) AS user_used, \
                    COALESCE(sum(total_tokens), 0)::bigint AS total_tokens \
             FROM ( \
               SELECT user_id, total_tokens, created_at FROM member_ai_turns \
               UNION ALL \
               SELECT user_id, total_tokens, created_at FROM member_ai_assists \
             ) requests \
             WHERE created_at >= (date_trunc('day', now() AT TIME ZONE 'Asia/Seoul') AT TIME ZONE 'Asia/Seoul')",
        )
        .bind(uid)
        .fetch_one(&self.pool)
        .await
    }

    pub async fn member_assist_image_usage(&self, uid: i64) -> Result<MemberAiImageUsageRow, sqlx::Error> {
        sqlx::query_as::<_, MemberAiImageUsageRow>(
            "SELECT count(*) AS site_used, count(*) FILTER (WHERE user_id = $1) AS user_used \
             FROM member_ai_assists \
             WHERE action = 'image' \
               AND created_at >= (date_trunc('day', now() AT TIME ZONE 'Asia/Seoul') AT TIME ZONE 'Asia/Seoul')",
        )
        .bind(uid)
        .fetch_one(&self.pool)
        .await
    }

    pub async fn list_member_ai_threads(&self, uid: i64) -> Result<Vec<MemberAiThreadRow>, sqlx::Error> {
        sqlx::query_as::<_, MemberAiThreadRow>(
            "SELECT id, title, updated_at FROM member_ai_threads WHERE user_id = $1 ORDER BY id DESC LIMIT 100",
        )
        .bind(uid)
        .fetch_all(&self.pool)
        .await
    }

    pub async fn find_member_ai_thread(
        &self,
        thread_id: i64,
        uid: i64,
    ) -> Result<Option<(i64, String)>, sqlx::Error> {
        sqlx::query_as("SELECT id, title FROM member_ai_threads WHERE id = $1 AND user_id = $2")
            .bind(thread_id)
            .bind(uid)
            .fetch_optional(&self.pool)
            .await
    }

    pub async fn list_member_ai_turns(
        &self,
        uid: i64,
        thread_id: i64,
        before_id: i64,
    ) -> Result<Vec<MemberAiTurnRow>, sqlx::Error> {
        sqlx::query_as::<_, MemberAiTurnRow>(
            "SELECT id, thread_id, request_id, prompt, answer, state, error_code, created_at, finished_at \
             FROM member_ai_turns \
             WHERE user_id = $1 AND thread_id = $2 AND id < $3 \
             ORDER BY id DESC LIMIT 31",
        )
        .bind(uid)
        .bind(thread_id)
        .bind(before_id)
        .fetch_all(&self.pool)
        .await
    }

    pub async fn list_member_ai_turn_context(
        &self,
        uid: i64,
        thread_id: i64,
        before_turn_id: i64,
    ) -> Result<Vec<(String, String)>, sqlx::Error> {
        sqlx::query_as(
            "SELECT prompt, COALESCE(answer, '') FROM member_ai_turns \
             WHERE user_id = $1 AND thread_id = $2 AND state = 'complete' AND id < $3 \
             ORDER BY id DESC LIMIT 10",
        )
        .bind(uid)
        .bind(thread_id)
        .bind(before_turn_id)
        .fetch_all(&self.pool)
        .await
    }

    pub async fn reserve_member_ai_turn_tx(
        &self,
        uid: i64,
        thread_id: Option<i64>,
        text: &str,
        request_id: Uuid,
        key_present: bool,
        model: &str,
    ) -> Result<ReserveAiTurnOutcome, sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        let cfg: Option<MemberAiSettingsRow> = sqlx::query_as(
            "SELECT enabled, user_daily, site_daily, image_enabled, image_user_daily, image_site_daily \
             FROM member_ai_settings WHERE id = 1 FOR UPDATE",
        )
        .fetch_optional(&mut *tx)
        .await?;
        let Some(config) = cfg else {
            tx.rollback().await?;
            return Ok(ReserveAiTurnOutcome::Denied("storage", 503));
        };

        let existing: Option<MemberAiTurnRow> = sqlx::query_as(
            "SELECT id, thread_id, request_id, prompt, answer, state, error_code, created_at, finished_at \
             FROM member_ai_turns WHERE user_id = $1 AND request_id = $2",
        )
        .bind(uid)
        .bind(request_id)
        .fetch_optional(&mut *tx)
        .await?;
        if let Some(ex) = existing {
            tx.commit().await?;
            if ex.prompt != text || thread_id.is_some_and(|tid| tid != ex.thread_id) {
                return Ok(ReserveAiTurnOutcome::Conflict);
            }
            return Ok(ReserveAiTurnOutcome::Existing(ex));
        }

        if let Some(tid) = thread_id {
            let own: Option<i64> = sqlx::query_scalar(
                "SELECT id FROM member_ai_threads WHERE id = $1 AND user_id = $2",
            )
            .bind(tid)
            .bind(uid)
            .fetch_optional(&mut *tx)
            .await?;
            if own.is_none() {
                tx.rollback().await?;
                return Ok(ReserveAiTurnOutcome::NotFound);
            }
        }

        if !config.enabled || !key_present {
            tx.rollback().await?;
            return Ok(ReserveAiTurnOutcome::Denied("unavailable", 503));
        }
        let usage = self.member_ai_usage(uid).await?;
        if usage.user_used >= i64::from(config.user_daily) {
            tx.rollback().await?;
            return Ok(ReserveAiTurnOutcome::Denied("user_limit", 429));
        }
        if usage.site_used >= i64::from(config.site_daily) {
            tx.rollback().await?;
            return Ok(ReserveAiTurnOutcome::Denied("site_limit", 429));
        }

        sqlx::query(
            "UPDATE member_ai_turns SET state = 'failed', error_code = 'interrupted', finished_at = now() \
             WHERE state = 'pending' AND created_at < now() - interval '120 seconds'",
        )
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "UPDATE member_ai_assists SET state = 'failed', error_code = 'interrupted', finished_at = now() \
             WHERE state = 'pending' AND created_at < now() - interval '120 seconds'",
        )
        .execute(&mut *tx)
        .await?;

        let (total_pend, mine_pend): (i64, i64) = sqlx::query_as(
            "SELECT count(*), count(*) FILTER (WHERE user_id = $1) \
             FROM (SELECT user_id FROM member_ai_turns WHERE state = 'pending' UNION ALL SELECT user_id FROM member_ai_assists WHERE state = 'pending') reqs",
        )
        .bind(uid)
        .fetch_one(&mut *tx)
        .await?;
        if mine_pend > 0 {
            tx.rollback().await?;
            return Ok(ReserveAiTurnOutcome::Denied("busy", 409));
        }
        if total_pend >= 2 {
            tx.rollback().await?;
            return Ok(ReserveAiTurnOutcome::Denied("site_busy", 429));
        }

        let final_tid = match thread_id {
            Some(tid) => tid,
            None => {
                let collapsed: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
                let title: String = collapsed.chars().take(60).collect();
                sqlx::query_scalar(
                    "INSERT INTO member_ai_threads (user_id, title) VALUES ($1, $2) RETURNING id",
                )
                .bind(uid)
                .bind(title)
                .fetch_one(&mut *tx)
                .await?
            }
        };

        let turn: MemberAiTurnRow = sqlx::query_as(
            "INSERT INTO member_ai_turns (user_id, thread_id, request_id, prompt, model) \
             VALUES ($1, $2, $3, $4, $5) \
             RETURNING id, thread_id, request_id, prompt, answer, state, error_code, created_at, finished_at",
        )
        .bind(uid)
        .bind(final_tid)
        .bind(request_id)
        .bind(text)
        .bind(model)
        .fetch_one(&mut *tx)
        .await?;

        tx.commit().await?;
        Ok(ReserveAiTurnOutcome::Reserved(turn))
    }

    pub async fn complete_member_ai_turn(
        &self,
        turn_id: i64,
        uid: i64,
        thread_id: i64,
        answer: &str,
        in_tok: Option<i32>,
        out_tok: Option<i32>,
        tot_tok: Option<i32>,
    ) -> Result<Option<MemberAiTurnRow>, sqlx::Error> {
        let row: Option<MemberAiTurnRow> = sqlx::query_as(
            "UPDATE member_ai_turns \
             SET answer = $1, state = 'complete', finished_at = now(), input_tokens = $2, output_tokens = $3, total_tokens = $4 \
             WHERE id = $5 AND user_id = $6 AND state = 'pending' \
             RETURNING id, thread_id, request_id, prompt, answer, state, error_code, created_at, finished_at",
        )
        .bind(answer)
        .bind(in_tok)
        .bind(out_tok)
        .bind(tot_tok)
        .bind(turn_id)
        .bind(uid)
        .fetch_optional(&self.pool)
        .await?;
        if row.is_some() {
            sqlx::query("UPDATE member_ai_threads SET updated_at = now() WHERE id = $1 AND user_id = $2")
                .bind(thread_id)
                .bind(uid)
                .execute(&self.pool)
                .await?;
        }
        Ok(row)
    }

    pub async fn fail_member_ai_turn(
        &self,
        turn_id: i64,
        uid: i64,
        reason: &str,
    ) -> Result<Option<MemberAiTurnRow>, sqlx::Error> {
        sqlx::query_as(
            "UPDATE member_ai_turns SET state = 'failed', error_code = $1, finished_at = now() \
             WHERE id = $2 AND user_id = $3 AND state = 'pending' \
             RETURNING id, thread_id, request_id, prompt, answer, state, error_code, created_at, finished_at",
        )
        .bind(reason)
        .bind(turn_id)
        .bind(uid)
        .fetch_optional(&self.pool)
        .await
    }

    pub async fn list_member_ai_assists(
        &self,
        uid: i64,
        peer_id: i64,
    ) -> Result<Vec<MemberAiAssistRow>, sqlx::Error> {
        sqlx::query_as::<_, MemberAiAssistRow>(
            "SELECT id, request_id, peer_id, action, input, language, aspect, source_message_id, \
                    state, result, error_code, stored_name, created_at \
             FROM member_ai_assists \
             WHERE user_id = $1 AND peer_id = $2 \
             ORDER BY created_at DESC LIMIT 8",
        )
        .bind(uid)
        .bind(peer_id)
        .fetch_all(&self.pool)
        .await
    }

    pub async fn find_member_ai_assist_by_req(
        &self,
        uid: i64,
        peer_id: i64,
        request_id: Uuid,
    ) -> Result<Option<MemberAiAssistRow>, sqlx::Error> {
        sqlx::query_as::<_, MemberAiAssistRow>(
            "SELECT id, request_id, peer_id, action, input, language, aspect, source_message_id, \
                    state, result, error_code, stored_name, created_at \
             FROM member_ai_assists \
             WHERE user_id = $1 AND peer_id = $2 AND request_id = $3",
        )
        .bind(uid)
        .bind(peer_id)
        .bind(request_id)
        .fetch_optional(&self.pool)
        .await
    }

    pub async fn find_message_body_for_translate(
        &self,
        msg_id: i64,
        uid: i64,
        peer_id: i64,
    ) -> Result<Option<String>, sqlx::Error> {
        sqlx::query_scalar(
            "SELECT body FROM member_messages \
             WHERE id = $1 AND ((sender_id = $2 AND recipient_id = $3) OR (sender_id = $3 AND recipient_id = $2))",
        )
        .bind(msg_id)
        .bind(uid)
        .bind(peer_id)
        .fetch_optional(&self.pool)
        .await
    }

    pub async fn reserve_member_assist_tx(
        &self,
        uid: i64,
        peer_id: i64,
        request_id: Uuid,
        action: &str,
        language: &str,
        aspect: &str,
        source_id: Option<i64>,
        input_text: &str,
        key_present: bool,
        model: &str,
    ) -> Result<ReserveAssistOutcome, sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        let cfg: Option<MemberAiSettingsRow> = sqlx::query_as(
            "SELECT enabled, user_daily, site_daily, image_enabled, image_user_daily, image_site_daily \
             FROM member_ai_settings WHERE id = 1 FOR UPDATE",
        )
        .fetch_optional(&mut *tx)
        .await?;
        let Some(config) = cfg else {
            tx.rollback().await?;
            return Ok(ReserveAssistOutcome::Denied("storage", 503));
        };

        let existing: Option<MemberAiAssistRow> = sqlx::query_as(
            "SELECT id, request_id, peer_id, action, input, language, aspect, source_message_id, \
                    state, result, error_code, stored_name, created_at \
             FROM member_ai_assists WHERE user_id = $1 AND request_id = $2",
        )
        .bind(uid)
        .bind(request_id)
        .fetch_optional(&mut *tx)
        .await?;
        if let Some(ex) = existing {
            tx.commit().await?;
            if ex.peer_id != peer_id
                || ex.input != input_text
                || ex.action != action
                || ex.language != language
                || ex.aspect != aspect
                || ex.source_message_id != source_id
            {
                return Ok(ReserveAssistOutcome::Conflict);
            }
            return Ok(ReserveAssistOutcome::Existing(ex));
        }

        if !config.enabled || !key_present {
            tx.rollback().await?;
            return Ok(ReserveAssistOutcome::Denied("unavailable", 503));
        }
        let usage = self.member_ai_usage(uid).await?;
        if usage.user_used >= i64::from(config.user_daily) {
            tx.rollback().await?;
            return Ok(ReserveAssistOutcome::Denied("user_limit", 429));
        }
        if usage.site_used >= i64::from(config.site_daily) {
            tx.rollback().await?;
            return Ok(ReserveAssistOutcome::Denied("site_limit", 429));
        }
        sqlx::query(
            "UPDATE member_ai_turns SET state = 'failed', error_code = 'interrupted', finished_at = now() \
             WHERE state = 'pending' AND created_at < now() - interval '120 seconds'",
        )
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "UPDATE member_ai_assists SET state = 'failed', error_code = 'interrupted', finished_at = now() \
             WHERE state = 'pending' AND created_at < now() - interval '120 seconds'",
        )
        .execute(&mut *tx)
        .await?;

        let (total_pend, mine_pend): (i64, i64) = sqlx::query_as(
            "SELECT count(*), count(*) FILTER (WHERE user_id = $1) \
             FROM (SELECT user_id FROM member_ai_turns WHERE state = 'pending' UNION ALL SELECT user_id FROM member_ai_assists WHERE state = 'pending') reqs",
        )
        .bind(uid)
        .fetch_one(&mut *tx)
        .await?;
        if mine_pend > 0 {
            tx.rollback().await?;
            return Ok(ReserveAssistOutcome::Denied("busy", 409));
        }
        if total_pend >= 2 {
            tx.rollback().await?;
            return Ok(ReserveAssistOutcome::Denied("site_busy", 429));
        }

        if action == "image" {
            if !config.image_enabled {
                tx.rollback().await?;
                return Ok(ReserveAssistOutcome::Denied("image_disabled", 403));
            }
            let img_usage = self.member_assist_image_usage(uid).await?;
            if img_usage.user_used >= i64::from(config.image_user_daily)
                || img_usage.site_used >= i64::from(config.image_site_daily)
            {
                tx.rollback().await?;
                return Ok(ReserveAssistOutcome::Denied("image_limit", 429));
            }
            let bytes_used: i64 = sqlx::query_scalar(
                "SELECT (COALESCE(sum(image_bytes), 0) + count(*) FILTER (WHERE action = 'image' AND state = 'pending') * 6291456)::bigint \
                 FROM member_ai_assists",
            )
            .fetch_one(&mut *tx)
            .await?;
            if bytes_used > 536_870_912 - 6_291_456 {
                tx.rollback().await?;
                return Ok(ReserveAssistOutcome::Denied("image_storage", 503));
            }
        }

        let new_id = Uuid::new_v4();
        let row: MemberAiAssistRow = sqlx::query_as(
            "INSERT INTO member_ai_assists (id, user_id, peer_id, request_id, action, source_message_id, input, language, aspect, model) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10) \
             RETURNING id, request_id, peer_id, action, input, language, aspect, source_message_id, state, result, error_code, stored_name, created_at",
        )
        .bind(new_id)
        .bind(uid)
        .bind(peer_id)
        .bind(request_id)
        .bind(action)
        .bind(source_id)
        .bind(input_text)
        .bind(language)
        .bind(aspect)
        .bind(model)
        .fetch_one(&mut *tx)
        .await?;

        tx.commit().await?;
        Ok(ReserveAssistOutcome::Reserved(row))
    }

    pub async fn complete_member_assist(
        &self,
        id: Uuid,
        uid: i64,
        result_text: Option<&str>,
        stored_name: Option<&str>,
        image_mime: Option<&str>,
        image_bytes: Option<i32>,
        image_sha256: Option<&str>,
        in_tok: Option<i32>,
        out_tok: Option<i32>,
        tot_tok: Option<i32>,
    ) -> Result<Option<MemberAiAssistRow>, sqlx::Error> {
        sqlx::query_as(
            "UPDATE member_ai_assists \
             SET state = 'complete', result = $1, stored_name = $2, image_mime = $3, image_bytes = $4, image_sha256 = $5, \
                 input_tokens = $6, output_tokens = $7, total_tokens = $8, finished_at = now() \
             WHERE id = $9 AND user_id = $10 AND state = 'pending' \
             RETURNING id, request_id, peer_id, action, input, language, aspect, source_message_id, state, result, error_code, stored_name, created_at",
        )
        .bind(result_text)
        .bind(stored_name)
        .bind(image_mime)
        .bind(image_bytes)
        .bind(image_sha256)
        .bind(in_tok)
        .bind(out_tok)
        .bind(tot_tok)
        .bind(id)
        .bind(uid)
        .fetch_optional(&self.pool)
        .await
    }

    pub async fn fail_member_assist(
        &self,
        id: Uuid,
        uid: i64,
        reason: &str,
    ) -> Result<Option<MemberAiAssistRow>, sqlx::Error> {
        sqlx::query_as(
            "UPDATE member_ai_assists SET state = 'failed', error_code = $1, finished_at = now() \
             WHERE id = $2 AND user_id = $3 AND state = 'pending' \
             RETURNING id, request_id, peer_id, action, input, language, aspect, source_message_id, state, result, error_code, stored_name, created_at",
        )
        .bind(reason)
        .bind(id)
        .bind(uid)
        .fetch_optional(&self.pool)
        .await
    }

    pub async fn find_accessible_ai_attachment(
        &self,
        id: Uuid,
        uid: i64,
    ) -> Result<Option<MemberAssistAttachmentRow>, sqlx::Error> {
        sqlx::query_as::<_, MemberAssistAttachmentRow>(
            "SELECT a.stored_name, a.image_mime, a.image_sha256 \
             FROM member_ai_assists a \
             WHERE a.id = $1 AND a.state = 'complete' AND a.action = 'image' AND a.stored_name IS NOT NULL \
               AND (a.user_id = $2 OR EXISTS ( \
                 SELECT 1 FROM member_messages m WHERE m.ai_attachment_id = a.id \
                   AND (m.sender_id = $2 OR m.recipient_id = $2) \
               ))",
        )
        .bind(id)
        .bind(uid)
        .fetch_optional(&self.pool)
        .await
    }

    pub async fn deliver_watchdog_messenger_alerts(
        &self,
        sender_username: &str,
        body_text: &str,
        event_id: Uuid,
    ) -> Result<usize, sqlx::Error> {
        let trimmed: String = body_text.trim().chars().take(4000).collect();
        if trimmed.is_empty() {
            return Ok(0);
        }

        let sender_id: Option<i64> = sqlx::query_scalar(
            "SELECT id FROM users \
             WHERE username = $1 AND is_active AND (expires_at IS NULL OR expires_at > now())",
        )
        .bind(sender_username)
        .fetch_optional(&self.pool)
        .await?;

        let Some(sender_id) = sender_id else {
            return Ok(0);
        };

        let admin_ids: Vec<i64> = sqlx::query_scalar(
            "SELECT id FROM users \
             WHERE role = 'Admin' AND is_active AND (expires_at IS NULL OR expires_at > now()) \
               AND id <> $1 AND username NOT LIKE 'claude\\_%' AND username NOT LIKE 'qa\\_%'",
        )
        .bind(sender_id)
        .fetch_all(&self.pool)
        .await?;

        let mut sent = 0usize;
        for recipient_id in admin_ids {
            let digest = sha256_str(&format!("{event_id}:{recipient_id}"));
            let Ok(raw_u128) = u128::from_str_radix(&digest[..32], 16) else {
                continue;
            };
            let mut bytes = raw_u128.to_be_bytes();
            bytes[6] = (bytes[6] & 0x0f) | 0x40;
            bytes[8] = (bytes[8] & 0x3f) | 0x80;
            let req_id = Uuid::from_bytes(bytes);

            let res = sqlx::query(
                "INSERT INTO member_messages (sender_id, recipient_id, body, request_id) \
                 VALUES ($1, $2, $3, $4) \
                 ON CONFLICT (sender_id, request_id) WHERE request_id IS NOT NULL DO NOTHING",
            )
            .bind(sender_id)
            .bind(recipient_id)
            .bind(&trimmed)
            .bind(req_id)
            .execute(&self.pool)
            .await?;

            if res.rows_affected() > 0 {
                sent += 1;
            }
        }
        Ok(sent)
    }
}

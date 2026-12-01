use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Mirrors `users` table in `db/schema.sql`.
#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct UserRow {
    pub id: i64,
    pub username: String,
    #[serde(skip_serializing)]
    pub password_hash: String,
    pub role: String,
    pub team_id: Option<i64>,
    pub is_active: bool,
    pub failed_count: i32,
    pub locked_until: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub expires_at: Option<DateTime<Utc>>,
    #[serde(skip_serializing)]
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
}

/// Mirrors `sessions` table in `db/schema.sql` (`id` is SHA-256 hex of cookie token).
#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct SessionRow {
    pub id: String,
    pub user_id: i64,
    pub created_at: DateTime<Utc>,
    pub last_seen_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    pub ip: Option<String>,
    pub user_agent: Option<String>,
    pub reauth_at: Option<DateTime<Utc>>,
}

/// Mirrors `permissions` table in `db/schema.sql`.
#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct PermissionRow {
    pub role: String,
    pub access_level: String,
    pub can_read: bool,
    pub can_upload: bool,
}

/// Mirrors `files` table in `db/schema.sql`.
#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct FileRow {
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
    pub scan_status: String,
    pub exec_content: bool,
    pub created_at: DateTime<Utc>,
    pub deleted_at: Option<DateTime<Utc>>,
    pub deleted_by: Option<i64>,
    pub purged_at: Option<DateTime<Utc>>,
    pub sensitive_flags: Vec<String>,
    pub folder_id: Option<i64>,
}

/// Mirrors `audit_logs` append-only table in `db/schema.sql`.
#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct AuditLogEntry {
    pub id: i64,
    pub happened_at: DateTime<Utc>,
    pub request_id: Uuid,
    pub actor_id: Option<i64>,
    pub actor_name: Option<String>,
    pub actor_role: Option<String>,
    pub action: String,
    pub target_type: Option<String>,
    pub target_id: Option<i64>,
    pub target_name: Option<String>,
    pub access_level: Option<String>,
    pub result: String,
    pub reason: Option<String>,
    pub ip: Option<String>,
    pub user_agent: Option<String>,
    pub detail: Option<serde_json::Value>,
    pub summary: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct TeamRow {
    pub id: i64,
    pub name: String,
    pub is_active: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct FolderRow {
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
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct FileListItem {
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
    pub team_name: Option<String>,
    pub uploaded_by: i64,
    pub uploader_username: String,
    pub uploader_display_name: Option<String>,
    pub scan_status: String,
    pub exec_content: bool,
    pub program: bool,
    pub sensitive_flags: Vec<String>,
    pub created_at: DateTime<Utc>,
    pub deleted_at: Option<DateTime<Utc>>,
    pub purged_at: Option<DateTime<Utc>>,
    pub folder_id: Option<i64>,
    pub folder_name: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct ShareLinkRow {
    pub id: i64,
    pub file_id: i64,
    pub file_public_id: Uuid,
    pub file_name: String,
    pub created_by: i64,
    pub creator_username: String,
    pub expires_at: DateTime<Utc>,
    pub max_downloads: i32,
    pub download_count: i32,
    pub revoked_at: Option<DateTime<Utc>>,
    pub reason_text: Option<String>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone)]
pub struct ShareDownloadInfo {
    pub share_id: i64,
    pub file_id: i64,
    pub original_name: String,
    pub stored_name: String,
    pub mime: String,
    pub sha256: String,
    pub size_bytes: i64,
    pub access_level: String,
    pub issued_by: String,
    pub issuer_id: i64,
    pub issuer_role: String,
}

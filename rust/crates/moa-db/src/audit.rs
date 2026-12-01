use std::fs::OpenOptions;
use std::io::Write;
use std::path::Path;

use chrono::{DateTime, Utc};
use serde::Serialize;
use uuid::Uuid;

use crate::Database;

#[derive(Debug, Clone)]
pub struct AuditInput<'a> {
    pub request_id: Uuid,
    pub actor_id: Option<i64>,
    pub actor_name: Option<&'a str>,
    pub actor_role: Option<&'a str>,
    pub action: &'a str,
    pub target_type: Option<&'a str>,
    pub target_id: Option<i64>,
    pub target_name: Option<&'a str>,
    pub access_level: Option<&'a str>,
    pub result: &'a str,
    pub reason: Option<&'a str>,
    pub ip: Option<&'a str>,
    pub user_agent: Option<&'a str>,
    pub detail: Option<&'a serde_json::Value>,
    pub summary: &'a str,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct ActivityItem {
    pub happened_at: DateTime<Utc>,
    pub action: String,
    pub summary: String,
    pub result: String,
}

#[derive(Serialize)]
struct AuditFileLine<'a> {
    happened_at: String,
    request_id: String,
    actor_id: Option<i64>,
    actor_name: Option<&'a str>,
    actor_role: Option<&'a str>,
    action: &'a str,
    target_type: Option<&'a str>,
    target_id: Option<i64>,
    target_name: Option<&'a str>,
    access_level: Option<&'a str>,
    result: &'a str,
    reason: Option<&'a str>,
    ip: Option<&'a str>,
    summary: &'a str,
}

impl Database {
    pub async fn insert_audit_log(
        &self,
        input: &AuditInput<'_>,
        log_file: &Path,
    ) -> Result<(), sqlx::Error> {
        sqlx::query(
            "INSERT INTO audit_logs \
             (request_id, actor_id, actor_name, actor_role, action, target_type, target_id, \
              target_name, access_level, result, reason, ip, user_agent, detail, summary) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12::inet, $13, $14, $15)",
        )
        .bind(input.request_id)
        .bind(input.actor_id)
        .bind(input.actor_name)
        .bind(input.actor_role)
        .bind(input.action)
        .bind(input.target_type)
        .bind(input.target_id)
        .bind(input.target_name)
        .bind(input.access_level)
        .bind(input.result)
        .bind(input.reason)
        .bind(input.ip)
        .bind(input.user_agent)
        .bind(input.detail)
        .bind(input.summary)
        .execute(&self.pool)
        .await?;

        let line = AuditFileLine {
            happened_at: Utc::now().to_rfc3339(),
            request_id: input.request_id.to_string(),
            actor_id: input.actor_id,
            actor_name: input.actor_name,
            actor_role: input.actor_role,
            action: input.action,
            target_type: input.target_type,
            target_id: input.target_id,
            target_name: input.target_name,
            access_level: input.access_level,
            result: input.result,
            reason: input.reason,
            ip: input.ip,
            summary: input.summary,
        };

        if let Ok(json_line) = serde_json::to_string(&line) {
            if let Some(parent) = log_file.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            match OpenOptions::new().create(true).append(true).open(log_file) {
                Ok(mut f) => {
                    if let Err(err) = writeln!(f, "{json_line}") {
                        tracing::error!(error = %err, "failed to write audit log file");
                    }
                }
                Err(err) => {
                    tracing::error!(error = %err, path = %log_file.display(), "failed to open audit log file");
                }
            }
        }

        Ok(())
    }

    pub async fn list_my_activity(
        &self,
        user_id: i64,
        page: i64,
        per_page: i64,
    ) -> Result<(Vec<ActivityItem>, i64), sqlx::Error> {
        let safe_page = page.max(1);
        let safe_limit = per_page.clamp(1, 50);
        let offset = (safe_page - 1) * safe_limit;

        let items = sqlx::query_as::<_, ActivityItem>(
            "SELECT happened_at, action, summary, result \
             FROM audit_logs \
             WHERE actor_id = $1 \
             ORDER BY happened_at DESC, id DESC \
             LIMIT $2 OFFSET $3",
        )
        .bind(user_id)
        .bind(safe_limit)
        .bind(offset)
        .fetch_all(&self.pool)
        .await?;

        let total: i64 = sqlx::query_scalar("SELECT count(*) FROM audit_logs WHERE actor_id = $1")
            .bind(user_id)
            .fetch_one(&self.pool)
            .await?;

        Ok((items, total))
    }
}

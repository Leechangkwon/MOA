//! CLI batch workers ported 1:1 from legacy PHP scripts:
//! - `purge_trash.php` -> `cmd_purge_trash`
//! - `community_purge.php` + `lib/attachment_purge.php` -> `cmd_community_purge`
//! - `memories_cleanup.php` -> `cmd_memories_cleanup`
//! - `privacy_purge.php` -> `cmd_privacy_purge`
//! - `scan_pending.php` -> `cmd_scan_pending`
//! - `community_automations.php` -> `cmd_community_automations`
//! - `assistant_worker.php` -> `cmd_assistant_worker`
//! - `client_diagnostics_rollup.php` -> `cmd_diagnostics_rollup`

use std::collections::{BTreeMap, HashMap};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, Datelike, Duration as ChronoDuration, NaiveDate, TimeZone, Timelike, Utc};
use reqwest::Client;
use serde_json::{json, Map, Value};
use sqlx::{FromRow, PgPool, Postgres, Row};
use std::process::Command;
use uuid::Uuid;

use moa_community::automations_handlers::process_automation_batch;
use moa_community::context::CommunityState;
use moa_core::authz::{can_admin, next_forced_step};
use moa_core::config::AppConfig;
use moa_core::fetch_guard::{check_fetch_target, resolve_public_ip};
use moa_core::gemini::valid_gemini_key;
use moa_core::security::sha256_hex;
use moa_core::storage::{is_valid_stored_name, storage_path_for};
use moa_core::RequestContext;
use moa_db::audit::AuditInput;
use moa_db::Database;
use moa_web::assets::load_legal_docs_config;

const LOCK_SCAN_PENDING: i64 = 74626720;
const LOCK_COMMUNITY_AUTOMATIONS: i64 = 74626721;
const LOCK_COMMUNITY_AI_INDEX: i64 = 74626722;
const LOCK_DIAGNOSTICS_ROLLUP: i64 = 74626713;

const AI_EMBED_MODEL: &str = "gemini-embedding-2";
const ASSISTANT_LEASE_SECS: i32 = 60;
const ASSISTANT_MAX_ATTEMPTS: i32 = 3;

// ─── Shared CLI Helpers ──────────────────────────────────────────────────────

fn parse_env_file_opt(args: &[String]) -> Option<PathBuf> {
    super::option_val(args, "--env-file").map(PathBuf::from)
}

fn parse_int_opt(
    args: &[String],
    name: &str,
    default: i64,
    min: i64,
    max: i64,
) -> Result<i64, String> {
    let Some(raw) = super::option_val(args, name) else {
        return Ok(default);
    };
    let v: i64 = raw
        .trim()
        .parse()
        .map_err(|_| format!("invalid integer for {name}: {raw}"))?;
    Ok(v.clamp(min, max))
}

fn env_truthy(val: Option<&str>) -> bool {
    matches!(
        val.map(str::trim).unwrap_or("").to_ascii_lowercase().as_str(),
        "1" | "true" | "yes" | "on"
    )
}

fn is_valid_uuid_v4_stored_name(name: &str) -> bool {
    if !is_valid_stored_name(name) {
        return false;
    }
    let Some((stem, _ext)) = name.split_once('.') else {
        return false;
    };
    if !stem
        .bytes()
        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b) || b == b'-')
    {
        return false;
    }
    Uuid::parse_str(stem)
        .map(|u| u.get_version_num() == 4)
        .unwrap_or(false)
}

fn shard_path_for(storage_dir: &Path, stored_name: &str, namespace: &str) -> Result<PathBuf, String> {
    if !is_valid_uuid_v4_stored_name(stored_name) {
        return Err(format!("invalid stored_name: {stored_name}"));
    }
    if let Ok(meta) = std::fs::symlink_metadata(storage_dir) {
        if meta.file_type().is_symlink() {
            return Err("storage_dir must not be a symlink".to_string());
        }
    }
    if namespace.is_empty() {
        return storage_path_for(storage_dir, stored_name).map_err(|e| e.to_string());
    }
    if namespace == "attachments" {
        let ns_dir = storage_dir.join("attachments");
        if let Ok(meta) = std::fs::symlink_metadata(&ns_dir) {
            if meta.file_type().is_symlink() {
                return Err("attachments dir must not be a symlink".to_string());
            }
        }
        let prefix = &stored_name[..2];
        let sub_dir = ns_dir.join(prefix);
        if let Ok(meta) = std::fs::symlink_metadata(&sub_dir) {
            if meta.file_type().is_symlink() {
                return Err("attachments shard dir must not be a symlink".to_string());
            }
        }
        return Ok(sub_dir.join(stored_name));
    }
    Err(format!("unsupported storage namespace: {namespace}"))
}

async fn remove_regular_file_if_exists(path: &Path) -> Result<(), String> {
    match tokio::fs::symlink_metadata(path).await {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err(format!("refusing to remove symlink: {}", path.display()));
            }
            if !meta.is_file() {
                return Err(format!("refusing to remove non-file: {}", path.display()));
            }
            match tokio::fs::remove_file(path).await {
                Ok(()) => Ok(()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(e) => Err(format!("remove_file {} failed: {e}", path.display())),
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("stat {} failed: {e}", path.display())),
    }
}

async fn purge_storage_file(
    storage_dir: &Path,
    stored_name: &str,
    namespace: &str,
) -> Result<(), String> {
    let path = shard_path_for(storage_dir, stored_name, namespace)?;
    remove_regular_file_if_exists(&path).await
}

struct WorkerLock {
    _file: std::fs::File,
    _conn: sqlx::pool::PoolConnection<Postgres>,
}

async fn acquire_worker_lock(
    pool: &PgPool,
    lock_path: &Path,
    advisory_key: i64,
) -> Result<Option<WorkerLock>, String> {
    if let Some(parent) = lock_path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("create lock parent failed: {e}"))?;
    }
    if let Ok(meta) = std::fs::symlink_metadata(lock_path) {
        if meta.file_type().is_symlink() {
            return Err(format!("lockfile must not be a symlink: {}", lock_path.display()));
        }
    }
    let file = {
        let mut opts = std::fs::OpenOptions::new();
        opts.create(true).read(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o640);
        }
        opts.open(lock_path)
            .map_err(|e| format!("open lockfile {} failed: {e}", lock_path.display()))?
    };

    let mut conn = pool
        .acquire()
        .await
        .map_err(|e| format!("acquire lock connection failed: {e}"))?;
    let locked: bool = sqlx::query_scalar("SELECT pg_try_advisory_lock($1)")
        .bind(advisory_key)
        .fetch_one(&mut *conn)
        .await
        .map_err(|e| format!("pg_try_advisory_lock failed: {e}"))?;
    if !locked {
        return Ok(None);
    }
    Ok(Some(WorkerLock {
        _file: file,
        _conn: conn,
    }))
}

async fn insert_audit_in_tx(
    tx: &mut sqlx::Transaction<'_, Postgres>,
    input: &AuditInput<'_>,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO audit_logs
            (request_id, actor_id, actor_name, actor_role, action, target_type, target_id,
             target_name, access_level, result, reason, ip, user_agent, detail, summary)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, NULLIF($12, '')::INET, $13, $14, $15)",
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
    .execute(&mut **tx)
    .await?;
    Ok(())
}

fn append_audit_line_best_effort(log_file: &Path, input: &AuditInput<'_>) {
    let now_kst = Utc::now().with_timezone(&super::kst_offset()).to_rfc3339();
    let entry = json!({
        "happened_at": now_kst,
        "request_id": input.request_id,
        "actor_id": input.actor_id,
        "actor_name": input.actor_name,
        "actor_role": input.actor_role,
        "action": input.action,
        "target_type": input.target_type,
        "target_id": input.target_id,
        "target_name": input.target_name,
        "access_level": input.access_level,
        "result": input.result,
        "reason": input.reason,
        "ip": input.ip,
        "user_agent": input.user_agent,
        "detail": input.detail,
        "summary": input.summary,
    });
    if let Err(e) = super::cli_append_line(log_file, &entry.to_string(), 0o640) {
        eprintln!("[audit] warning: could not append audit log file: {e}");
    }
}

async fn insert_audit_with_pool(
    pool: &PgPool,
    log_file: &Path,
    input: &AuditInput<'_>,
) -> Result<(), String> {
    sqlx::query(
        "INSERT INTO audit_logs
            (request_id, actor_id, actor_name, actor_role, action, target_type, target_id,
             target_name, access_level, result, reason, ip, user_agent, detail, summary)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, NULLIF($12, '')::INET, $13, $14, $15)",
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
    .execute(pool)
    .await
    .map_err(|e| format!("insert audit_logs failed: {e}"))?;
    append_audit_line_best_effort(log_file, input);
    Ok(())
}

async fn drain_attachment_purge_queue(
    pool: &PgPool,
    storage_dir: &Path,
    max: i64,
) -> (usize, Vec<Map<String, Value>>) {
    let rows: Vec<String> = match sqlx::query_scalar(
        "SELECT stored_name FROM community.page_attachment_purge_queue
         ORDER BY queued_at ASC, stored_name ASC
         LIMIT $1",
    )
    .bind(max)
    .fetch_all(pool)
    .await
    {
        Ok(r) => r,
        Err(e) => {
            let mut m = Map::new();
            m.insert("stage".to_string(), json!("select_queue"));
            m.insert("error".to_string(), json!(e.to_string()));
            return (0, vec![m]);
        }
    };

    let mut removed = 0usize;
    let mut failures = Vec::new();
    for stored_name in rows {
        if let Err(e) = purge_storage_file(storage_dir, &stored_name, "attachments").await {
            let mut m = Map::new();
            m.insert("stored_name".to_string(), json!(stored_name));
            m.insert("error".to_string(), json!(e));
            failures.push(m);
            continue;
        }
        match sqlx::query(
            "DELETE FROM community.page_attachment_purge_queue WHERE stored_name = $1",
        )
        .bind(&stored_name)
        .execute(pool)
        .await
        {
            Ok(_) => removed += 1,
            Err(e) => {
                let mut m = Map::new();
                m.insert("stored_name".to_string(), json!(stored_name));
                m.insert("error".to_string(), json!(e.to_string()));
                failures.push(m);
            }
        }
    }
    (removed, failures)
}

async fn connect_owner_pgpass(env_file: Option<&Path>) -> Result<PgPool, String> {
    let pgpass_path = super::load_env_var_raw(env_file, "TBOX_OWNER_PGPASS")
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/etc/tbox-v2/owner.pgpass"));
    let expected_role = super::load_env_var_raw(env_file, "TBOX_OWNER_DB_USER")
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            super::load_env_var_raw(env_file, "TBOX_OWNER_ROLE").filter(|s| !s.trim().is_empty())
        })
        .unwrap_or_else(|| "tbox_owner".to_string());
    super::connect_pgpass(&pgpass_path, &expected_role).await
}

fn read_secret_file_checked(path: &Path) -> Result<String, String> {
    let meta = std::fs::symlink_metadata(path)
        .map_err(|e| format!("secret file unavailable ({}): {e}", path.display()))?;
    if meta.file_type().is_symlink() {
        return Err(format!("secret file must not be symlink: {}", path.display()));
    }
    if !meta.is_file() {
        return Err(format!("secret path is not a regular file: {}", path.display()));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let mode = meta.mode() & 0o777;
        if mode & 0o037 != 0 || mode == 0 {
            return Err(format!(
                "secret file permissions too permissive ({mode:o}): {}",
                path.display()
            ));
        }
    }
    let raw = std::fs::read_to_string(path)
        .map_err(|e| format!("failed to read secret {}: {e}", path.display()))?;
    let trimmed = raw.trim().to_string();
    if trimmed.is_empty() {
        return Err(format!("empty secret file: {}", path.display()));
    }
    Ok(trimmed)
}

// ─── 1. cmd_purge_trash (scripts/purge_trash.php) ────────────────────────────

#[derive(FromRow)]
struct TrashFileRow {
    id: i64,
    original_name: String,
    stored_name: String,
    access_level: String,
    deleted_at: DateTime<Utc>,
}

pub async fn cmd_purge_trash(args: &[String]) -> i32 {
    let env_file = parse_env_file_opt(args);
    let dry_run = super::has_flag(args, "--dry-run");
    let days = match parse_int_opt(args, "--days", 30, 1, 9999) {
        Ok(v) => v as i32,
        Err(e) => {
            eprintln!("[purge_trash] {e}");
            return super::EXIT_BAD_USAGE;
        }
    };
    let limit = match parse_int_opt(args, "--limit", 500, 1, 99999) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("[purge_trash] {e}");
            return super::EXIT_BAD_USAGE;
        }
    };

    let (cfg, db) = match super::load_db_and_config(env_file.as_deref()).await {
        Ok(v) => v,
        Err(e) => {
            eprintln!("[purge_trash] {e}");
            return super::EXIT_FAIL;
        }
    };

    let rows = match sqlx::query_as::<_, TrashFileRow>(
        "SELECT id, original_name, stored_name, access_level, deleted_at
         FROM files
         WHERE deleted_at IS NOT NULL
           AND purged_at IS NULL
           AND deleted_at < now() - make_interval(days => $1)
         ORDER BY deleted_at ASC, id ASC
         LIMIT $2",
    )
    .bind(days)
    .bind(limit)
    .fetch_all(db.pool())
    .await
    {
        Ok(r) => r,
        Err(e) => {
            eprintln!("[purge_trash] query failed: {e}");
            return super::EXIT_FAIL;
        }
    };

    if rows.is_empty() {
        println!("[purge_trash] 대상 파일이 없습니다 (cutoff=-{days}d).");
        return super::EXIT_OK;
    }

    let mut ok = 0usize;
    let mut fail = 0usize;

    for row in rows {
        if dry_run {
            println!(
                "[dry-run] id={} stored={} name={} deleted_at={}",
                row.id,
                row.stored_name,
                row.original_name,
                row.deleted_at.with_timezone(&super::kst_offset()).to_rfc3339()
            );
            ok += 1;
            continue;
        }

        let req_id = Uuid::new_v4();
        let detail = json!({
            "route": "cli:purge_trash",
            "stored_name": row.stored_name,
            "days": days,
        });
        let summary = format!(
            "휴지통에 30일 넘게 있던 {} 등급 파일 「{}」 을(를) 배치가 영구 삭제했습니다",
            row.access_level, row.original_name
        );

        let mut tx = match db.pool().begin().await {
            Ok(t) => t,
            Err(e) => {
                eprintln!("[purge_trash] begin tx failed for id={}: {e}", row.id);
                fail += 1;
                continue;
            }
        };

        let locked_id: Option<i64> = match sqlx::query_scalar(
            "SELECT id FROM files
             WHERE id = $1 AND deleted_at IS NOT NULL AND purged_at IS NULL
             FOR UPDATE",
        )
        .bind(row.id)
        .fetch_optional(&mut *tx)
        .await
        {
            Ok(v) => v,
            Err(e) => {
                let _ = tx.rollback().await;
                eprintln!("[purge_trash] lock failed for id={}: {e}", row.id);
                fail += 1;
                continue;
            }
        };

        if locked_id.is_none() {
            let _ = tx.rollback().await;
            continue;
        }

        if let Err(e) = sqlx::query("UPDATE files SET purged_at = now() WHERE id = $1")
            .bind(row.id)
            .execute(&mut *tx)
            .await
        {
            let _ = tx.rollback().await;
            eprintln!("[purge_trash] update failed for id={}: {e}", row.id);
            fail += 1;
            continue;
        }

        let audit_allow = AuditInput {
            request_id: req_id,
            actor_id: None,
            actor_name: Some("batch:purge_trash"),
            actor_role: Some("System"),
            action: "file.purge",
            target_type: Some("file"),
            target_id: Some(row.id),
            target_name: Some(&row.original_name),
            access_level: Some(&row.access_level),
            result: "allow",
            reason: None,
            ip: None,
            user_agent: None,
            detail: Some(&detail),
            summary: &summary,
        };

        if let Err(e) = insert_audit_in_tx(&mut tx, &audit_allow).await {
            let _ = tx.rollback().await;
            eprintln!("[purge_trash] audit tx failed for id={}: {e}", row.id);
            fail += 1;
            continue;
        }

        if let Err(err_msg) = purge_storage_file(&cfg.storage_dir, &row.stored_name, "").await {
            let _ = tx.rollback().await;
            eprintln!("[purge_trash] 실패 id={}: {err_msg}", row.id);
            let err_detail = json!({
                "route": "cli:purge_trash",
                "stored_name": row.stored_name,
                "error": err_msg,
            });
            let err_summary = format!(
                "휴지통 파일 「{}」 영구 삭제 중 오류가 나서 건너뛰었습니다 (점검 필요)",
                row.original_name
            );
            let err_audit = AuditInput {
                request_id: Uuid::new_v4(),
                actor_id: None,
                actor_name: Some("batch:purge_trash"),
                actor_role: Some("System"),
                action: "file.purge",
                target_type: Some("file"),
                target_id: Some(row.id),
                target_name: Some(&row.original_name),
                access_level: Some(&row.access_level),
                result: "error",
                reason: Some("purge_failed"),
                ip: None,
                user_agent: None,
                detail: Some(&err_detail),
                summary: &err_summary,
            };
            let _ = db.insert_audit_log(&err_audit, &cfg.audit_log_file).await;
            fail += 1;
            continue;
        }

        if let Err(e) = tx.commit().await {
            eprintln!("[purge_trash] commit failed for id={}: {e}", row.id);
            fail += 1;
            continue;
        }

        append_audit_line_best_effort(&cfg.audit_log_file, &audit_allow);
        ok += 1;
    }

    println!(
        "[purge_trash] 완료: 성공={ok} 실패={fail} (dry_run={}, days={days})",
        if dry_run { "true" } else { "false" }
    );
    if fail > 0 {
        super::EXIT_FAIL
    } else {
        super::EXIT_OK
    }
}

// ─── 2. cmd_community_purge (scripts/community_purge.php) ────────────────────

#[derive(FromRow)]
struct CommunityPurgedRow {
    page_id: i64,
    page_public_id: Uuid,
    was_title: String,
}

pub async fn cmd_community_purge(args: &[String]) -> i32 {
    let env_file = parse_env_file_opt(args);
    let run = super::has_flag(args, "--run");
    let max = match parse_int_opt(args, "--max", 500, 1, 5000) {
        Ok(v) => v as i32,
        Err(e) => {
            eprintln!("[community_purge] {e}");
            return super::EXIT_BAD_USAGE;
        }
    };

    let cfg = match super::load_config(env_file.as_deref()) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("[community_purge] config load failed: {e}");
            return super::EXIT_FAIL;
        }
    };
    let owner_pool = match connect_owner_pgpass(env_file.as_deref()).await {
        Ok(p) => p,
        Err(e) => {
            eprintln!("[community_purge] owner pgpass connect failed: {e}");
            return super::EXIT_FAIL;
        }
    };

    let mut tx = match owner_pool.begin().await {
        Ok(t) => t,
        Err(e) => {
            eprintln!("[community_purge] begin tx failed: {e}");
            return super::EXIT_FAIL;
        }
    };

    let rows = match sqlx::query_as::<_, CommunityPurgedRow>(
        "SELECT page_id, page_public_id, was_title FROM community.purge_trash($1, $2)",
    )
    .bind(!run)
    .bind(max)
    .fetch_all(&mut *tx)
    .await
    {
        Ok(r) => r,
        Err(e) => {
            let _ = tx.rollback().await;
            eprintln!("[community_purge] community.purge_trash failed: {e}");
            let err_detail = json!({
                "route": "cli:community_purge",
                "error": e.to_string(),
            });
            let err_audit = AuditInput {
                request_id: Uuid::new_v4(),
                actor_id: None,
                actor_name: Some("batch:community_purge"),
                actor_role: Some("System"),
                action: "page.purge",
                target_type: Some("system"),
                target_id: None,
                target_name: Some("community.pages"),
                access_level: None,
                result: "error",
                reason: Some("purge_failed"),
                ip: None,
                user_agent: None,
                detail: Some(&err_detail),
                summary: "커뮤니티 휴지통 영구 삭제 중 오류가 나서 멈췄습니다 (점검 필요)",
            };
            let _ = insert_audit_with_pool(&owner_pool, &cfg.audit_log_file, &err_audit).await;
            return super::EXIT_FAIL;
        }
    };

    if !run {
        let queued_att: i64 = sqlx::query_scalar(
            "SELECT COUNT(*)::BIGINT FROM community.page_attachment_purge_queue",
        )
        .fetch_one(&mut *tx)
        .await
        .unwrap_or(0);
        let _ = tx.rollback().await;
        println!(
            "[dry] 영구 삭제 대상 커뮤니티 페이지: {}건 (대기열 문서 첨부 파일: {}개)",
            rows.len(),
            queued_att
        );
        for r in &rows {
            println!("  page_id={} public_id={} title={}", r.page_id, r.page_public_id, r.was_title);
        }
        return super::EXIT_OK;
    }

    if let Err(e) = tx.commit().await {
        eprintln!("[community_purge] commit failed: {e}");
        return super::EXIT_FAIL;
    }

    let (att_removed, att_failures) =
        drain_attachment_purge_queue(&owner_pool, &cfg.storage_dir, max as i64).await;

    let page_ids: Vec<i64> = rows.iter().map(|r| r.page_id).collect();
    let public_ids: Vec<String> = rows.iter().map(|r| r.page_public_id.to_string()).collect();

    if !att_failures.is_empty() {
        let detail = json!({
            "route": "cli:community_purge",
            "purged_count": rows.len(),
            "page_ids": page_ids,
            "page_public_ids": public_ids,
            "attachment_files": att_removed,
            "attachment_failures": att_failures,
        });
        let err_audit = AuditInput {
            request_id: Uuid::new_v4(),
            actor_id: None,
            actor_name: Some("batch:community_purge"),
            actor_role: Some("System"),
            action: "page.purge",
            target_type: Some("system"),
            target_id: None,
            target_name: Some("community.pages"),
            access_level: None,
            result: "error",
            reason: Some("purge_failed"),
            ip: None,
            user_agent: None,
            detail: Some(&detail),
            summary: "커뮤니티 휴지통 영구 삭제 중 오류가 나서 멈췄습니다 (점검 필요)",
        };
        let _ = insert_audit_with_pool(&owner_pool, &cfg.audit_log_file, &err_audit).await;
        println!("영구 삭제 완료: {}건", rows.len());
        println!("문서 첨부 파일: {}개 지움 (실패 {}개)", att_removed, att_failures.len());
        return super::EXIT_FAIL;
    }

    if !rows.is_empty() || att_removed > 0 {
        let detail = json!({
            "route": "cli:community_purge",
            "purged_count": rows.len(),
            "page_ids": page_ids,
            "page_public_ids": public_ids,
            "attachment_files": att_removed,
        });
        let allow_audit = AuditInput {
            request_id: Uuid::new_v4(),
            actor_id: None,
            actor_name: Some("batch:community_purge"),
            actor_role: Some("System"),
            action: "page.purge",
            target_type: Some("system"),
            target_id: None,
            target_name: Some("community.pages"),
            access_level: None,
            result: "allow",
            reason: None,
            ip: None,
            user_agent: None,
            detail: Some(&detail),
            summary: "휴지통에 30일 넘게 있던 커뮤니티 페이지를 배치가 영구 삭제했습니다 (건수·페이지 번호는 상세 기록)",
        };
        if let Err(e) = insert_audit_with_pool(&owner_pool, &cfg.audit_log_file, &allow_audit).await {
            eprintln!("[community_purge] audit insert failed: {e}");
            return super::EXIT_FAIL;
        }
    }

    println!("영구 삭제 완료: {}건", rows.len());
    println!("문서 첨부 파일: {att_removed}개 지움");
    super::EXIT_OK
}

// ─── 3. cmd_memories_cleanup (scripts/memories_cleanup.php) ──────────────────

pub async fn cmd_memories_cleanup(args: &[String]) -> i32 {
    let env_file = parse_env_file_opt(args);
    let apply = super::has_flag(args, "--apply");

    let (cfg, db) = match super::load_db_and_config(env_file.as_deref()).await {
        Ok(v) => v,
        Err(e) => {
            eprintln!("[memories_cleanup] {e}");
            return super::EXIT_FAIL;
        }
    };

    let ready: bool = sqlx::query_scalar("SELECT to_regclass('community.memory_media') IS NOT NULL")
        .fetch_one(db.pool())
        .await
        .unwrap_or(false);
    if !ready {
        println!(
            "{}",
            if apply {
                "Removed: 0"
            } else {
                "Dry run, unattached uploads older than seven days: 0"
            }
        );
        return super::EXIT_OK;
    }

    let stale_ids: Vec<Uuid> = match sqlx::query_scalar(
        "SELECT id FROM community.memory_media
         WHERE post_id IS NULL
           AND created_at < now() - interval '7 days'
         ORDER BY created_at ASC, id ASC",
    )
    .fetch_all(db.pool())
    .await
    {
        Ok(ids) => ids,
        Err(e) => {
            eprintln!("[memories_cleanup] query failed: {e}");
            return super::EXIT_FAIL;
        }
    };

    if !apply {
        println!(
            "Dry run, unattached uploads older than seven days: {}",
            stale_ids.len()
        );
        return super::EXIT_OK;
    }

    let memories_dir = cfg.storage_dir.join("memories");
    if let Ok(meta) = std::fs::symlink_metadata(&memories_dir) {
        if meta.file_type().is_symlink() {
            eprintln!("[memories_cleanup] memories storage dir must not be a symlink");
            return super::EXIT_FAIL;
        }
    }

    let mut removed = 0usize;
    let mut had_err = false;
    for media_id in stale_ids {
        let disk_path = memories_dir.join(media_id.to_string());
        if let Err(e) = remove_regular_file_if_exists(&disk_path).await {
            eprintln!("[memories_cleanup] file removal error for {media_id}: {e}");
            had_err = true;
            continue;
        }
        match sqlx::query(
            "DELETE FROM community.memory_media WHERE id = $1 AND post_id IS NULL",
        )
        .bind(media_id)
        .execute(db.pool())
        .await
        {
            Ok(res) => {
                if res.rows_affected() > 0 {
                    removed += 1;
                }
            }
            Err(e) => {
                eprintln!("[memories_cleanup] delete row error for {media_id}: {e}");
                had_err = true;
            }
        }
    }

    println!("Removed: {removed}");
    if had_err {
        super::EXIT_FAIL
    } else {
        super::EXIT_OK
    }
}

// ─── 4. cmd_privacy_purge (scripts/privacy_purge.php) ────────────────────────

fn json_i64(val: &Value, keys: &[&str]) -> i64 {
    for k in keys {
        if let Some(v) = val.get(*k) {
            if let Some(n) = v.as_i64() {
                return n;
            }
            if let Some(s) = v.as_str() {
                if let Ok(n) = s.parse::<i64>() {
                    return n;
                }
            }
        }
    }
    0
}

fn collect_unlink_targets(val: &Value, keys: &[&str]) -> Vec<String> {
    let mut out = Vec::new();
    for k in keys {
        if let Some(arr) = val.get(*k).and_then(Value::as_array) {
            for item in arr {
                if let Some(s) = item.as_str() {
                    if !s.trim().is_empty() {
                        out.push(s.trim().to_string());
                    }
                } else if let Some(obj) = item.as_object() {
                    for sub in ["stored_name", "id", "media_id", "path", "name"] {
                        if let Some(s) = obj.get(sub).and_then(Value::as_str) {
                            if !s.trim().is_empty() {
                                out.push(s.trim().to_string());
                                break;
                            }
                        }
                    }
                }
            }
        }
    }
    out
}

async fn privacy_purge_unlink(
    storage_dir: &Path,
    targets: &[String],
) -> (usize, Vec<Map<String, Value>>) {
    let memories_dir = storage_dir.join("memories");
    let mut removed = 0usize;
    let mut failures = Vec::new();

    for raw in targets {
        let entry = raw.trim();
        if entry.is_empty() {
            continue;
        }
        let target_path = if Uuid::parse_str(entry).is_ok() {
            Ok(memories_dir.join(entry))
        } else if let Some(rest) = entry.strip_prefix("memories/") {
            if Uuid::parse_str(rest).is_ok() {
                Ok(memories_dir.join(rest))
            } else {
                Err(format!("invalid memory file entry: {entry}"))
            }
        } else if is_valid_uuid_v4_stored_name(entry) {
            shard_path_for(storage_dir, entry, "")
        } else {
            Err(format!("unrecognized purge file target: {entry}"))
        };

        match target_path {
            Ok(path) => match remove_regular_file_if_exists(&path).await {
                Ok(()) => removed += 1,
                Err(e) => {
                    let mut m = Map::new();
                    m.insert("target".to_string(), json!(entry));
                    m.insert("error".to_string(), json!(e));
                    failures.push(m);
                }
            },
            Err(e) => {
                let mut m = Map::new();
                m.insert("target".to_string(), json!(entry));
                m.insert("error".to_string(), json!(e));
                failures.push(m);
            }
        }
    }

    (removed, failures)
}

pub async fn cmd_privacy_purge(args: &[String]) -> i32 {
    let env_file = parse_env_file_opt(args);
    let run = super::has_flag(args, "--run");
    let max_rows = match parse_int_opt(args, "--max", 5000, 1, 50000) {
        Ok(v) => v as i32,
        Err(e) => {
            eprintln!("[privacy_purge] {e}");
            return super::EXIT_BAD_USAGE;
        }
    };
    let max_accounts = match parse_int_opt(args, "--accounts", 20, 1, 500) {
        Ok(v) => v as i32,
        Err(e) => {
            eprintln!("[privacy_purge] {e}");
            return super::EXIT_BAD_USAGE;
        }
    };

    let cfg = match super::load_config(env_file.as_deref()) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("[privacy_purge] config load failed: {e}");
            return super::EXIT_FAIL;
        }
    };
    let owner_pool = match connect_owner_pgpass(env_file.as_deref()).await {
        Ok(p) => p,
        Err(e) => {
            eprintln!("[privacy_purge] owner pgpass connect failed: {e}");
            return super::EXIT_FAIL;
        }
    };

    let prefix = if run { "" } else { "[dry] " };

    // ── ① 보관 기간 만료 레코드 (privacy_purge_expired + invite_requests) ───────
    let mut tx1 = match owner_pool.begin().await {
        Ok(t) => t,
        Err(e) => {
            eprintln!("[privacy_purge] begin tx1 failed: {e}");
            return super::EXIT_FAIL;
        }
    };

    let expired_raw: Option<Value> = match sqlx::query_scalar(
        "SELECT to_jsonb(r) FROM public.privacy_purge_expired($1, $2) AS r",
    )
    .bind(!run)
    .bind(max_rows)
    .fetch_optional(&mut *tx1)
    .await
    {
        Ok(v) => v,
        Err(e) => {
            let _ = tx1.rollback().await;
            eprintln!("[privacy_purge] privacy_purge_expired failed: {e}");
            let err_detail = json!({ "route": "cli:privacy_purge", "phase": "expired", "error": e.to_string() });
            let err_audit = AuditInput {
                request_id: Uuid::new_v4(),
                actor_id: None,
                actor_name: Some("batch:privacy_purge"),
                actor_role: Some("System"),
                action: "privacy.purge",
                target_type: Some("system"),
                target_id: None,
                target_name: Some("privacy_retention"),
                access_level: None,
                result: "error",
                reason: Some("purge_failed"),
                ip: None,
                user_agent: None,
                detail: Some(&err_detail),
                summary: "보관 기간이 지난 기록을 파기하던 중 오류가 나서 멈췄습니다 (점검 필요)",
            };
            let _ = insert_audit_with_pool(&owner_pool, &cfg.audit_log_file, &err_audit).await;
            return super::EXIT_FAIL;
        }
    };

    let exp_val = expired_raw
        .as_ref()
        .and_then(|v| v.get("privacy_purge_expired"))
        .or(expired_raw.as_ref())
        .cloned()
        .unwrap_or_else(|| json!({}));
    let counts_obj = exp_val.get("counts").unwrap_or(&exp_val);

    let c_member_messages = json_i64(counts_obj, &["member_messages"]);
    let c_member_ai_assists = json_i64(counts_obj, &["member_ai_assists"]);
    let c_member_ai_turns = json_i64(counts_obj, &["member_ai_turns"]);
    let c_member_ai_threads = json_i64(counts_obj, &["member_ai_threads"]);
    let c_community_messages = json_i64(counts_obj, &["community_messages"]);
    let c_community_gpt_turns = json_i64(counts_obj, &["community_gpt_turns"]);
    let c_community_ai_log = json_i64(counts_obj, &["community_ai_log"]);
    let c_community_ai_requests = json_i64(counts_obj, &["community_ai_requests"]);
    let c_memory_posts = json_i64(counts_obj, &["memory_posts"]);
    let c_travel_plans = json_i64(counts_obj, &["travel_plans"]);
    let c_audit_logs = json_i64(counts_obj, &["audit_logs"]);

    let expired_files = collect_unlink_targets(
        &exp_val,
        &["files", "unlink_files", "memory_files", "ai_files", "media_files"],
    );

    let invite_has_table: bool = sqlx::query_scalar(
        "SELECT to_regclass('public.invite_requests') IS NOT NULL",
    )
    .fetch_one(&mut *tx1)
    .await
    .unwrap_or(false);

    let invite_count: i64 = if invite_has_table {
        if !run {
            sqlx::query_scalar(
                "SELECT COUNT(*)::BIGINT FROM public.invite_requests
                 WHERE (decided_at IS NOT NULL AND decided_at < now() - interval '30 days')
                    OR (decided_at IS NULL AND created_at < now() - interval '30 days')",
            )
            .fetch_one(&mut *tx1)
            .await
            .unwrap_or(0)
        } else {
            sqlx::query_scalar(
                "WITH d AS (
                    DELETE FROM public.invite_requests
                    WHERE id IN (
                        SELECT id FROM public.invite_requests
                        WHERE (decided_at IS NOT NULL AND decided_at < now() - interval '30 days')
                           OR (decided_at IS NULL AND created_at < now() - interval '30 days')
                        ORDER BY id ASC
                        LIMIT $1
                    )
                    RETURNING id
                )
                SELECT COUNT(*)::BIGINT FROM d",
            )
            .bind(max_rows)
            .fetch_one(&mut *tx1)
            .await
            .unwrap_or(0)
        }
    } else {
        0
    };

    if run {
        if let Err(e) = tx1.commit().await {
            eprintln!("[privacy_purge] commit tx1 failed: {e}");
            return super::EXIT_FAIL;
        }
    } else {
        let _ = tx1.rollback().await;
    }

    let mut had_failure = false;
    let mut expired_file_failures = Vec::new();
    let expired_file_count = if run {
        let (removed, fails) = privacy_purge_unlink(&cfg.storage_dir, &expired_files).await;
        if !fails.is_empty() {
            had_failure = true;
            expired_file_failures = fails;
        }
        removed
    } else {
        expired_files.len()
    };

    println!(
        "{prefix}보관 기간 정리: member_messages={c_member_messages} member_ai_assists={c_member_ai_assists} member_ai_turns={c_member_ai_turns} member_ai_threads={c_member_ai_threads} community_messages={c_community_messages} community_gpt_turns={c_community_gpt_turns} community_ai_log={c_community_ai_log} community_ai_requests={c_community_ai_requests} memory_posts={c_memory_posts} travel_plans={c_travel_plans} audit_logs={c_audit_logs} 파일={expired_file_count}"
    );
    if invite_count > 0 {
        println!("{prefix}초대 요청 정리: invite_requests={invite_count}");
    }

    // ── ② 탈퇴 처리 후 30일 경과 계정 익명화 (privacy_purge_accounts) ────────
    let mut tx2 = match owner_pool.begin().await {
        Ok(t) => t,
        Err(e) => {
            eprintln!("[privacy_purge] begin tx2 failed: {e}");
            return super::EXIT_FAIL;
        }
    };

    let account_rows: Vec<Value> = match sqlx::query_scalar(
        "SELECT to_jsonb(r) FROM public.privacy_purge_accounts($1, $2) AS r",
    )
    .bind(!run)
    .bind(max_accounts)
    .fetch_all(&mut *tx2)
    .await
    {
        Ok(r) => r,
        Err(e) => {
            let _ = tx2.rollback().await;
            eprintln!("[privacy_purge] privacy_purge_accounts failed: {e}");
            return super::EXIT_FAIL;
        }
    };

    if run {
        if let Err(e) = tx2.commit().await {
            eprintln!("[privacy_purge] commit tx2 failed: {e}");
            return super::EXIT_FAIL;
        }
    } else {
        let _ = tx2.rollback().await;
    }

    let mut account_file_failures = Vec::new();
    let mut account_audit_events: Vec<Value> = Vec::new();

    if account_rows.is_empty() {
        println!("{prefix}탈퇴 계정: 대상 없음");
    } else {
        for raw_row in &account_rows {
            let row = raw_row.get("privacy_purge_accounts").unwrap_or(raw_row);
            let uid = json_i64(row, &["user_id", "id"]);
            let username = row
                .get("username")
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or_else(|| format!("user#{uid}"));
            let status = row
                .get("status")
                .or_else(|| row.get("outcome"))
                .or_else(|| row.get("result"))
                .and_then(Value::as_str)
                .unwrap_or("purged");

            let skip_reason = row
                .get("skip_reason")
                .or_else(|| row.get("reason"))
                .and_then(Value::as_str)
                .or(match status {
                    "still_active" => Some("still_active"),
                    "name_conflict" => Some("name_conflict"),
                    _ => None,
                });

            if let Some(reason) = skip_reason {
                println!("{prefix}탈퇴 계정 #{uid}: 건너뜀 ({reason})");
                if run {
                    let summary = if reason == "still_active" {
                        format!(
                            "탈퇴 처리한 계정 「{username}」 이(가) 다시 활성 상태라 배치가 익명화하지 않고 건너뛰었습니다 (점검 필요)"
                        )
                    } else {
                        format!(
                            "탈퇴 계정 「{username}」 을(를) 익명화하려 했지만 바꿀 아이디를 다른 계정이 이미 써서 건너뛰었습니다 (점검 필요)"
                        )
                    };
                    let detail = json!({
                        "route": "cli:privacy_purge",
                        "user_id": uid,
                        "reason": reason,
                    });
                    let skip_audit = AuditInput {
                        request_id: Uuid::new_v4(),
                        actor_id: None,
                        actor_name: Some("batch:privacy_purge"),
                        actor_role: Some("System"),
                        action: "account.purge",
                        target_type: Some("user"),
                        target_id: Some(uid),
                        target_name: Some(&username),
                        access_level: None,
                        result: "error",
                        reason: Some(reason),
                        ip: None,
                        user_agent: None,
                        detail: Some(&detail),
                        summary: &summary,
                    };
                    let _ =
                        insert_audit_with_pool(&owner_pool, &cfg.audit_log_file, &skip_audit).await;
                }
                continue;
            }

            let acc_counts = row.get("counts").unwrap_or(row);
            let m_posts = json_i64(acc_counts, &["memory_posts"]);
            let t_plans = json_i64(acc_counts, &["travel_plans"]);
            let p_pages = json_i64(acc_counts, &["personal_pages"]);
            let d_keys = json_i64(acc_counts, &["device_keys", "passkeys"]);
            let p_keys = json_i64(acc_counts, &["program_keys", "api_tokens"]);
            let anon = json_i64(acc_counts, &["anonymized"]);
            let acc_files = collect_unlink_targets(
                row,
                &["files", "unlink_files", "memory_files", "ai_files"],
            );

            let acc_file_count = if run {
                let (removed, fails) = privacy_purge_unlink(&cfg.storage_dir, &acc_files).await;
                if !fails.is_empty() {
                    had_failure = true;
                    account_file_failures.extend(fails);
                }
                removed
            } else {
                acc_files.len()
            };

            println!(
                "{prefix}탈퇴 계정 #{uid}: memory_posts={m_posts} travel_plans={t_plans} personal_pages={p_pages} device_keys={d_keys} program_keys={p_keys} anonymized={anon} 파일={acc_file_count}"
            );

            if run {
                let detail = json!({
                    "route": "cli:privacy_purge",
                    "user_id": uid,
                    "memory_posts": m_posts,
                    "travel_plans": t_plans,
                    "personal_pages": p_pages,
                    "device_keys": d_keys,
                    "program_keys": p_keys,
                    "anonymized": anon,
                    "files": acc_file_count,
                });
                let summary = format!(
                    "배치가 탈퇴 처리 30일이 지난 계정 「{username}」 을(를) 익명화하고 개인 공간 자료를 삭제했습니다 (건수는 상세 기록)"
                );
                let acc_audit = AuditInput {
                    request_id: Uuid::new_v4(),
                    actor_id: None,
                    actor_name: Some("batch:privacy_purge"),
                    actor_role: Some("System"),
                    action: "account.purge",
                    target_type: Some("user"),
                    target_id: Some(uid),
                    target_name: Some(&username),
                    access_level: None,
                    result: "allow",
                    reason: None,
                    ip: None,
                    user_agent: None,
                    detail: Some(&detail),
                    summary: &summary,
                };
                if let Err(e) =
                    insert_audit_with_pool(&owner_pool, &cfg.audit_log_file, &acc_audit).await
                {
                    eprintln!("[privacy_purge] account.purge audit failed: {e}");
                    had_failure = true;
                }
                account_audit_events.push(detail);
            }
        }
    }

    // ── ③ 첨부파일 대기열 비우기 (커밋 이후) ──────────────────────────────────
    if !run {
        let queued_att: i64 = sqlx::query_scalar(
            "SELECT COUNT(*)::BIGINT FROM community.page_attachment_purge_queue",
        )
        .fetch_one(&owner_pool)
        .await
        .unwrap_or(0);
        println!("[dry] 대기열의 문서 첨부 파일: {queued_att}개");
        return super::EXIT_OK;
    }

    let (att_removed, att_failures) =
        drain_attachment_purge_queue(&owner_pool, &cfg.storage_dir, max_rows as i64).await;
    if !att_failures.is_empty() {
        had_failure = true;
    }
    println!("문서 첨부 파일: {att_removed}개 지움");

    // ── ④ privacy.purge 감사 기록 ─────────────────────────────────────────────
    let total_expired = c_member_messages
        + c_member_ai_assists
        + c_member_ai_turns
        + c_member_ai_threads
        + c_community_messages
        + c_community_gpt_turns
        + c_community_ai_log
        + c_community_ai_requests
        + c_memory_posts
        + c_travel_plans
        + c_audit_logs
        + invite_count;

    if had_failure {
        let mut all_att_fails = expired_file_failures;
        all_att_fails.extend(account_file_failures);
        all_att_fails.extend(att_failures);
        let detail = json!({
            "route": "cli:privacy_purge",
            "counts": {
                "member_messages": c_member_messages,
                "member_ai_assists": c_member_ai_assists,
                "member_ai_turns": c_member_ai_turns,
                "member_ai_threads": c_member_ai_threads,
                "community_messages": c_community_messages,
                "community_gpt_turns": c_community_gpt_turns,
                "community_ai_log": c_community_ai_log,
                "community_ai_requests": c_community_ai_requests,
                "memory_posts": c_memory_posts,
                "travel_plans": c_travel_plans,
                "audit_logs": c_audit_logs,
                "invite_requests": invite_count,
            },
            "attachment_files": att_removed,
            "attachment_failures": all_att_fails,
        });
        let err_audit = AuditInput {
            request_id: Uuid::new_v4(),
            actor_id: None,
            actor_name: Some("batch:privacy_purge"),
            actor_role: Some("System"),
            action: "privacy.purge",
            target_type: Some("system"),
            target_id: None,
            target_name: Some("privacy_retention"),
            access_level: None,
            result: "error",
            reason: Some("purge_failed"),
            ip: None,
            user_agent: None,
            detail: Some(&detail),
            summary: "보관 기간이 지난 기록을 파기하던 중 오류가 나서 멈췄습니다 (점검 필요)",
        };
        let _ = insert_audit_with_pool(&owner_pool, &cfg.audit_log_file, &err_audit).await;
        return super::EXIT_FAIL;
    }

    if total_expired > 0 || expired_file_count > 0 || att_removed > 0 || !account_audit_events.is_empty() {
        let detail = json!({
            "route": "cli:privacy_purge",
            "counts": {
                "member_messages": c_member_messages,
                "member_ai_assists": c_member_ai_assists,
                "member_ai_turns": c_member_ai_turns,
                "member_ai_threads": c_member_ai_threads,
                "community_messages": c_community_messages,
                "community_gpt_turns": c_community_gpt_turns,
                "community_ai_log": c_community_ai_log,
                "community_ai_requests": c_community_ai_requests,
                "memory_posts": c_memory_posts,
                "travel_plans": c_travel_plans,
                "audit_logs": c_audit_logs,
                "invite_requests": invite_count,
            },
            "expired_files": expired_file_count,
            "attachment_files": att_removed,
            "accounts": account_audit_events,
        });
        let allow_audit = AuditInput {
            request_id: Uuid::new_v4(),
            actor_id: None,
            actor_name: Some("batch:privacy_purge"),
            actor_role: Some("System"),
            action: "privacy.purge",
            target_type: Some("system"),
            target_id: None,
            target_name: Some("privacy_retention"),
            access_level: None,
            result: "allow",
            reason: None,
            ip: None,
            user_agent: None,
            detail: Some(&detail),
            summary: "배치가 보관 기간이 지난 기록을 파기했습니다 (종류별 건수는 상세 기록)",
        };
        if let Err(e) = insert_audit_with_pool(&owner_pool, &cfg.audit_log_file, &allow_audit).await {
            eprintln!("[privacy_purge] audit failed: {e}");
            return super::EXIT_FAIL;
        }
    }

    super::EXIT_OK
}

// ─── 5. cmd_scan_pending (scripts/scan_pending.php) ──────────────────────────

#[derive(Clone)]
struct PendingScanItem {
    is_attachment: bool,
    id: i64,
    original_name: String,
    stored_name: String,
    access_level: Option<String>,
}

async fn move_to_quarantine(src: &Path, dst: &Path) -> Result<(), String> {
    if let Some(parent) = dst.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|e| format!("create quarantine dir failed: {e}"))?;
    }
    if let Ok(meta) = tokio::fs::symlink_metadata(dst).await {
        if meta.file_type().is_symlink() {
            return Err(format!("quarantine destination is symlink: {}", dst.display()));
        }
    }
    match tokio::fs::rename(src, dst).await {
        Ok(()) => {}
        Err(_) => {
            tokio::fs::copy(src, dst)
                .await
                .map_err(|e| format!("copy to quarantine failed: {e}"))?;
            tokio::fs::remove_file(src)
                .await
                .map_err(|e| format!("remove source after quarantine copy failed: {e}"))?;
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        tokio::fs::set_permissions(dst, std::fs::Permissions::from_mode(0o640))
            .await
            .map_err(|e| format!("chmod 0640 quarantine file failed: {e}"))?;
    }
    Ok(())
}

pub async fn cmd_scan_pending(args: &[String]) -> i32 {
    let env_file = parse_env_file_opt(args);
    let dry_run = super::has_flag(args, "--dry-run");
    let force_enabled = super::has_flag(args, "--force-enabled");
    let limit = match parse_int_opt(args, "--limit", 200, 1, 5000) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("[scan_pending] {e}");
            return super::EXIT_BAD_USAGE;
        }
    };
    let clamscan_bin = super::option_val(args, "--clamscan")
        .unwrap_or("/usr/bin/clamscan")
        .trim()
        .to_string();
    if clamscan_bin.is_empty() || clamscan_bin.contains('\0') {
        eprintln!("[scan_pending] invalid --clamscan path");
        return super::EXIT_BAD_USAGE;
    }

    let scan_enabled = force_enabled
        || env_truthy(super::load_env_var_raw(env_file.as_deref(), "SCAN_ENABLED").as_deref());
    if !scan_enabled {
        println!("[scan_pending] SCAN_ENABLED is off (skipping).");
        return super::EXIT_OK;
    }

    if !dry_run {
        match tokio::fs::metadata(&clamscan_bin).await {
            Ok(meta) if meta.is_file() => {}
            _ => {
                eprintln!("[scan_pending] clamscan binary not found: {clamscan_bin}");
                return super::EXIT_FAIL;
            }
        }
    }

    let (cfg, db) = match super::load_db_and_config(env_file.as_deref()).await {
        Ok(v) => v,
        Err(e) => {
            eprintln!("[scan_pending] {e}");
            return super::EXIT_FAIL;
        }
    };

    let lock_path = cfg.storage_dir.join("scan.lock");
    let _lock = match acquire_worker_lock(db.pool(), &lock_path, LOCK_SCAN_PENDING).await {
        Ok(Some(l)) => l,
        Ok(None) => {
            println!("[scan_pending] already running");
            return super::EXIT_OK;
        }
        Err(e) => {
            eprintln!("[scan_pending] lock error: {e}");
            return super::EXIT_FAIL;
        }
    };

    let quarantine_dir = super::cli_quarantine_dir(&cfg);
    if !dry_run {
        if let Err(e) = tokio::fs::create_dir_all(&quarantine_dir).await {
            eprintln!("[scan_pending] create quarantine dir failed: {e}");
            return super::EXIT_FAIL;
        }
    }

    let mut items: Vec<PendingScanItem> = Vec::new();
    match sqlx::query(
        "SELECT id, original_name, stored_name, access_level
         FROM files
         WHERE scan_status = 'pending' AND purged_at IS NULL
         ORDER BY created_at ASC, id ASC
         LIMIT $1",
    )
    .bind(limit)
    .fetch_all(db.pool())
    .await
    {
        Ok(rows) => {
            for r in rows {
                items.push(PendingScanItem {
                    is_attachment: false,
                    id: r.get::<i64, _>("id"),
                    original_name: r.get::<String, _>("original_name"),
                    stored_name: r.get::<String, _>("stored_name"),
                    access_level: Some(r.get::<String, _>("access_level")),
                });
            }
        }
        Err(e) => {
            eprintln!("[scan_pending] files query failed: {e}");
            return super::EXIT_FAIL;
        }
    }

    let has_attachments: bool = sqlx::query_scalar(
        "SELECT to_regclass('community.page_attachments') IS NOT NULL",
    )
    .fetch_one(db.pool())
    .await
    .unwrap_or(false);

    if has_attachments && (items.len() as i64) < limit {
        let rem = limit - (items.len() as i64);
        match sqlx::query(
            "SELECT id, original_name, stored_name
             FROM community.page_attachments
             WHERE scan_status = 'pending'
             ORDER BY created_at ASC, id ASC
             LIMIT $1",
        )
        .bind(rem)
        .fetch_all(db.pool())
        .await
        {
            Ok(rows) => {
                for r in rows {
                    items.push(PendingScanItem {
                        is_attachment: true,
                        id: r.get::<i64, _>("id"),
                        original_name: r.get::<String, _>("original_name"),
                        stored_name: r.get::<String, _>("stored_name"),
                        access_level: None,
                    });
                }
            }
            Err(e) => {
                eprintln!("[scan_pending] page_attachments query failed: {e}");
                return super::EXIT_FAIL;
            }
        }
    }

    let mut clean_count = 0usize;
    let mut infected_count = 0usize;
    let mut failed_count = 0usize;

    for item in items {
        let ns = if item.is_attachment { "attachments" } else { "" };
        let src_path = match shard_path_for(&cfg.storage_dir, &item.stored_name, ns) {
            Ok(p) => p,
            Err(e) => {
                eprintln!("[scan_pending] invalid path for id={}: {e}", item.id);
                failed_count += 1;
                continue;
            }
        };
        let q_path = quarantine_dir.join(&item.stored_name);

        if dry_run {
            println!(
                "[dry-run] kind={} id={} stored={} name={}",
                if item.is_attachment { "page_attachment" } else { "file" },
                item.id,
                item.stored_name,
                item.original_name
            );
            continue;
        }

        let src_exists = tokio::fs::symlink_metadata(&src_path)
            .await
            .map(|m| m.is_file() && !m.file_type().is_symlink())
            .unwrap_or(false);
        let q_exists = tokio::fs::symlink_metadata(&q_path)
            .await
            .map(|m| m.is_file() && !m.file_type().is_symlink())
            .unwrap_or(false);

        let (outcome, quarantined_earlier, scan_detail) = if !src_exists && q_exists {
            ("infected", true, "quarantined_earlier".to_string())
        } else if !src_exists {
            let err_detail = json!({
                "route": "cli:scan_pending",
                "stored_name": item.stored_name,
                "error": "source_file_missing",
            });
            let err_summary = format!(
                "파일 「{}」 검사 중 오류가 나서 다음 실행에 다시 시도합니다",
                item.original_name
            );
            let err_audit = AuditInput {
                request_id: Uuid::new_v4(),
                actor_id: None,
                actor_name: Some("batch:scan_pending"),
                actor_role: Some("System"),
                action: "file.scan",
                target_type: Some(if item.is_attachment { "page_attachment" } else { "file" }),
                target_id: Some(item.id),
                target_name: Some(&item.original_name),
                access_level: item.access_level.as_deref(),
                result: "error",
                reason: Some("scan_failed"),
                ip: None,
                user_agent: None,
                detail: Some(&err_detail),
                summary: &err_summary,
            };
            let _ = db.insert_audit_log(&err_audit, &cfg.audit_log_file).await;
            failed_count += 1;
            continue;
        } else {
            let bin_c = clamscan_bin.clone();
            let src_c = src_path.clone();
            let output = tokio::task::spawn_blocking(move || {
                Command::new(&bin_c)
                    .arg("--no-summary")
                    .arg("--stdout")
                    .arg("--infected")
                    .arg("--")
                    .arg(&src_c)
                    .output()
            })
            .await
            .map_err(|e| std::io::Error::other(e.to_string()))
            .and_then(|r| r);
            match output {
                Ok(out) => {
                    let code = out.status.code().unwrap_or(-1);
                    let stdout_s = String::from_utf8_lossy(&out.stdout).trim().to_string();
                    let stderr_s = String::from_utf8_lossy(&out.stderr).trim().to_string();
                    if code == 0 {
                        ("clean", false, stdout_s)
                    } else if code == 1 {
                        if let Err(e) = move_to_quarantine(&src_path, &q_path).await {
                            eprintln!(
                                "[scan_pending] quarantine failed for id={}: {e}",
                                item.id
                            );
                            failed_count += 1;
                            continue;
                        }
                        ("infected", false, stdout_s)
                    } else {
                        let err_detail = json!({
                            "route": "cli:scan_pending",
                            "stored_name": item.stored_name,
                            "exit_code": code,
                            "stderr": stderr_s,
                        });
                        let err_summary = format!(
                            "파일 「{}」 검사 중 오류가 나서 다음 실행에 다시 시도합니다",
                            item.original_name
                        );
                        let err_audit = AuditInput {
                            request_id: Uuid::new_v4(),
                            actor_id: None,
                            actor_name: Some("batch:scan_pending"),
                            actor_role: Some("System"),
                            action: "file.scan",
                            target_type: Some(if item.is_attachment {
                                "page_attachment"
                            } else {
                                "file"
                            }),
                            target_id: Some(item.id),
                            target_name: Some(&item.original_name),
                            access_level: item.access_level.as_deref(),
                            result: "error",
                            reason: Some("scan_failed"),
                            ip: None,
                            user_agent: None,
                            detail: Some(&err_detail),
                            summary: &err_summary,
                        };
                        let _ = db.insert_audit_log(&err_audit, &cfg.audit_log_file).await;
                        failed_count += 1;
                        continue;
                    }
                }
                Err(e) => {
                    eprintln!("[scan_pending] clamscan spawn error for id={}: {e}", item.id);
                    failed_count += 1;
                    continue;
                }
            }
        };

        let mut tx = match db.pool().begin().await {
            Ok(t) => t,
            Err(e) => {
                eprintln!("[scan_pending] begin tx failed for id={}: {e}", item.id);
                failed_count += 1;
                continue;
            }
        };

        let lock_sql = if item.is_attachment {
            "SELECT scan_status FROM community.page_attachments WHERE id = $1 FOR UPDATE"
        } else {
            "SELECT scan_status FROM files WHERE id = $1 FOR UPDATE"
        };
        let cur_status: Option<String> = match sqlx::query_scalar(lock_sql)
            .bind(item.id)
            .fetch_optional(&mut *tx)
            .await
        {
            Ok(v) => v,
            Err(e) => {
                let _ = tx.rollback().await;
                eprintln!("[scan_pending] lock row failed id={}: {e}", item.id);
                failed_count += 1;
                continue;
            }
        };
        if cur_status.as_deref() != Some("pending") {
            let _ = tx.rollback().await;
            continue;
        }

        let upd_sql = if item.is_attachment {
            "UPDATE community.page_attachments SET scan_status = $2 WHERE id = $1"
        } else {
            "UPDATE files SET scan_status = $2 WHERE id = $1"
        };
        if let Err(e) = sqlx::query(upd_sql)
            .bind(item.id)
            .bind(outcome)
            .execute(&mut *tx)
            .await
        {
            let _ = tx.rollback().await;
            eprintln!("[scan_pending] update scan_status failed id={}: {e}", item.id);
            failed_count += 1;
            continue;
        }

        let (audit_res, audit_reason, summary) = if outcome == "clean" {
            (
                "allow",
                None,
                format!("배치가 파일 「{}」 을(를) 검사했습니다 — 이상 없음", item.original_name),
            )
        } else {
            (
                "deny",
                Some("infected"),
                format!("배치가 파일 「{}」 에서 악성코드를 발견해 격리했습니다", item.original_name),
            )
        };
        let detail = json!({
            "route": "cli:scan_pending",
            "stored_name": item.stored_name,
            "scan_status": outcome,
            "quarantined_earlier": quarantined_earlier,
            "detail": scan_detail,
        });
        let audit_input = AuditInput {
            request_id: Uuid::new_v4(),
            actor_id: None,
            actor_name: Some("batch:scan_pending"),
            actor_role: Some("System"),
            action: "file.scan",
            target_type: Some(if item.is_attachment { "page_attachment" } else { "file" }),
            target_id: Some(item.id),
            target_name: Some(&item.original_name),
            access_level: item.access_level.as_deref(),
            result: audit_res,
            reason: audit_reason,
            ip: None,
            user_agent: None,
            detail: Some(&detail),
            summary: &summary,
        };

        if let Err(e) = insert_audit_in_tx(&mut tx, &audit_input).await {
            let _ = tx.rollback().await;
            eprintln!("[scan_pending] audit tx failed id={}: {e}", item.id);
            failed_count += 1;
            continue;
        }

        if let Err(e) = tx.commit().await {
            eprintln!("[scan_pending] commit failed id={}: {e}", item.id);
            failed_count += 1;
            continue;
        }

        append_audit_line_best_effort(&cfg.audit_log_file, &audit_input);
        if outcome == "clean" {
            clean_count += 1;
        } else {
            infected_count += 1;
        }
    }

    println!(
        "[scan_pending] done: clean={clean_count} infected={infected_count} failed={failed_count}"
    );
    if failed_count > 0 {
        super::EXIT_FAIL
    } else {
        super::EXIT_OK
    }
}

// ─── 6. cmd_community_automations (scripts/community_automations.php) ────────

async fn build_pinned_https_client(url_str: &str, allowed_hosts: &[String]) -> Result<Client, String> {
    let parsed = reqwest::Url::parse(url_str).map_err(|e| format!("invalid url: {e}"))?;
    let host = parsed
        .host_str()
        .ok_or_else(|| "missing host".to_string())?
        .to_ascii_lowercase();
    let port = parsed.port_or_known_default().unwrap_or(443);
    check_fetch_target(url_str, allowed_hosts, None)
        .await
        .map_err(|e| format!("fetch target denied: {e:?}"))?;
    let ip = resolve_public_ip(&host)
        .await
        .map_err(|e| format!("dns resolve denied: {e:?}"))?;
    Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .resolve(&host, SocketAddr::new(ip, port))
        .timeout(Duration::from_secs(10))
        .build()
        .map_err(|e| format!("http client build failed: {e}"))
}

async fn community_run_integrations(
    db: &Database,
    cfg: &AppConfig,
    rctx: &RequestContext,
) -> (usize, usize, usize, usize) {
    let mut hooks_sent = 0usize;
    let mut hooks_failed = 0usize;
    let mut conn_ok = 0usize;
    let mut conn_failed = 0usize;

    let hooks_exists: bool = sqlx::query_scalar(
        "SELECT to_regclass('community.notification_outbox') IS NOT NULL",
    )
    .fetch_one(db.pool())
    .await
    .unwrap_or(false);

    if hooks_exists {
        let rows = sqlx::query(
            "SELECT o.id AS outbox_id, o.hook_id, o.tries, n.kind, n.page_id, h.name AS hook_name, h.url_host
             FROM community.notification_outbox o
             JOIN community.notifications n ON n.id = o.notification_id
             JOIN community.messenger_hooks h ON h.id = o.hook_id
             WHERE o.status = 'pending' AND o.next_at <= now() AND h.is_active
             ORDER BY o.id ASC
             LIMIT 50",
        )
        .fetch_all(db.pool())
        .await
        .unwrap_or_default();

        for row in rows {
            let outbox_id: i64 = row.get("outbox_id");
            let hook_id: i64 = row.get("hook_id");
            let tries: i32 = row.get("tries");
            let kind: String = row.get("kind");
            let page_id: Option<i64> = row.get("page_id");
            let hook_name: String = row.get("hook_name");
            let url_host: String = row.get("url_host");

            let secret_path = PathBuf::from(format!("/etc/tbox-v2/hooks/{hook_id}.url"));
            let outcome: Result<(), String> = match read_secret_file_checked(&secret_path) {
                Ok(hook_url) => {
                    let allowed = vec![url_host.clone()];
                    match build_pinned_https_client(&hook_url, &allowed).await {
                        Ok(client) => {
                            let body = json!({
                                "kind": kind,
                                "page_id": page_id,
                                "hook": hook_name,
                            });
                            match client
                                .post(&hook_url)
                                .header(reqwest::header::CONTENT_TYPE, "application/json")
                                .body(body.to_string())
                                .send()
                                .await
                            {
                                Ok(resp) if resp.status().is_success() => Ok(()),
                                Ok(resp) => Err(format!("http_{}", resp.status().as_u16())),
                                Err(e) => Err(format!("request_error: {e}")),
                            }
                        }
                        Err(e) => Err(e),
                    }
                }
                Err(e) => Err(e),
            };

            match outcome {
                Ok(()) => {
                    let _ = sqlx::query(
                        "UPDATE community.notification_outbox
                         SET status = 'sent', sent_at = now(), tries = tries + 1, last_reason = NULL
                         WHERE id = $1",
                    )
                    .bind(outbox_id)
                    .execute(db.pool())
                    .await;
                    hooks_sent += 1;
                }
                Err(reason) => {
                    let next_tries = tries + 1;
                    let new_status = if next_tries >= 5 { "failed" } else { "pending" };
                    let backoff_secs = (60_i64 << next_tries.min(6)).min(3600) as i32;
                    let _ = sqlx::query(
                        "UPDATE community.notification_outbox
                         SET status = $2, tries = $3,
                             next_at = now() + make_interval(secs => $4),
                             last_reason = left($5, 200)
                         WHERE id = $1",
                    )
                    .bind(outbox_id)
                    .bind(new_status)
                    .bind(next_tries)
                    .bind(backoff_secs)
                    .bind(&reason)
                    .execute(db.pool())
                    .await;
                    hooks_failed += 1;
                }
            }
        }
    }

    let conn_exists: bool = sqlx::query_scalar(
        "SELECT to_regclass('community.data_connectors') IS NOT NULL",
    )
    .fetch_one(db.pool())
    .await
    .unwrap_or(false);

    if conn_exists {
        let connectors = sqlx::query(
            "SELECT id, name, url_host, url_path, schedule, last_run_at
             FROM community.data_connectors
             WHERE is_active
             ORDER BY id ASC",
        )
        .fetch_all(db.pool())
        .await
        .unwrap_or_default();

        for conn_row in connectors {
            let cid: i64 = conn_row.get("id");
            let cname: String = conn_row.get("name");
            let url_host: String = conn_row.get("url_host");
            let url_path: String = conn_row.get("url_path");
            let schedule: Value = conn_row.get("schedule");
            let last_run_at: Option<DateTime<Utc>> = conn_row.get("last_run_at");

            let interval_mins = schedule
                .get("interval_minutes")
                .and_then(Value::as_i64)
                .unwrap_or(60)
                .clamp(5, 1440);
            if let Some(last) = last_run_at {
                if Utc::now() - last < ChronoDuration::minutes(interval_mins) {
                    continue;
                }
            }

            let key_path = PathBuf::from(format!("/etc/tbox-v2/connectors/{cid}.key"));
            let token_res = read_secret_file_checked(&key_path);
            let url = format!("https://{url_host}{}", if url_path.starts_with('/') { url_path.as_str() } else { "/" });
            let allowed = vec![url_host.clone()];

            let sync_res: Result<String, String> = match token_res {
                Ok(api_key) => match build_pinned_https_client(&url, &allowed).await {
                    Ok(client) => match client.get(&url).bearer_auth(&api_key).send().await {
                        Ok(resp) if resp.status().is_success() => Ok("ok".to_string()),
                        Ok(resp) => Err(format!("http_{}", resp.status().as_u16())),
                        Err(e) => Err(format!("request_error: {e}")),
                    },
                    Err(e) => Err(e),
                },
                Err(e) => Err(e),
            };

            let (status_str, audit_res, reason_opt) = match &sync_res {
                Ok(s) => {
                    conn_ok += 1;
                    (s.as_str(), "allow", None)
                }
                Err(e) => {
                    conn_failed += 1;
                    (e.as_str(), "error", Some("connector_failed"))
                }
            };
            let _ = sqlx::query(
                "UPDATE community.data_connectors
                 SET last_run_at = now(), last_status = left($2, 100)
                 WHERE id = $1",
            )
            .bind(cid)
            .bind(status_str)
            .execute(db.pool())
            .await;

            let detail = json!({
                "route": "cli:community_automations",
                "connector_id": cid,
                "status": status_str,
            });
            let audit_input = AuditInput {
                request_id: rctx.request_id,
                actor_id: None,
                actor_name: Some("batch:community_automations"),
                actor_role: Some("System"),
                action: "integration.result",
                target_type: Some("data_connector"),
                target_id: Some(cid),
                target_name: Some(&cname),
                access_level: None,
                result: audit_res,
                reason: reason_opt,
                ip: None,
                user_agent: None,
                detail: Some(&detail),
                summary: "외부 연동 작업을 기록했습니다",
            };
            let _ = db.insert_audit_log(&audit_input, &cfg.audit_log_file).await;
        }
    }

    (hooks_sent, hooks_failed, conn_ok, conn_failed)
}

fn chunk_text_for_embedding(text: &str, max_chars: usize) -> Vec<String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let mut chunks = Vec::new();
    let mut current = String::new();
    for ch in trimmed.chars() {
        current.push(ch);
        if current.chars().count() >= max_chars {
            chunks.push(current.clone());
            current.clear();
        }
    }
    if !current.trim().is_empty() {
        chunks.push(current);
    }
    chunks
}

fn l2_normalize(mut v: Vec<f32>) -> Vec<f32> {
    let norm_sq: f64 = v.iter().map(|&x| (x as f64) * (x as f64)).sum();
    let norm = norm_sq.sqrt();
    if norm > 0.0 {
        for x in &mut v {
            *x = ((*x as f64) / norm) as f32;
        }
    }
    v
}

async fn call_gemini_embed(api_key: &str, text: &str) -> Result<Vec<f32>, String> {
    let url = format!(
        "https://generativelanguage.googleapis.com/v1beta/models/{AI_EMBED_MODEL}:embedContent"
    );
    let ip = resolve_public_ip("generativelanguage.googleapis.com")
        .await
        .map_err(|e| format!("gemini dns error: {e:?}"))?;
    let client = Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .resolve("generativelanguage.googleapis.com", SocketAddr::new(ip, 443))
        .timeout(Duration::from_secs(15))
        .build()
        .map_err(|e| format!("gemini client error: {e}"))?;

    let payload = json!({
        "model": format!("models/{AI_EMBED_MODEL}"),
        "content": { "parts": [{ "text": text }] },
        "outputDimensionality": 768
    });
    let resp = client
        .post(&url)
        .header("x-goog-api-key", api_key)
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .body(payload.to_string())
        .send()
        .await
        .map_err(|e| format!("gemini request failed: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("gemini status {}", resp.status().as_u16()));
    }
    let raw_bytes = resp
        .bytes()
        .await
        .map_err(|e| format!("gemini invalid body: {e}"))?;
    let body: Value = serde_json::from_slice(&raw_bytes)
        .map_err(|e| format!("gemini invalid json: {e}"))?;
    let vals = body
        .get("embedding")
        .and_then(|e| e.get("values"))
        .and_then(Value::as_array)
        .ok_or_else(|| "missing embedding values".to_string())?;
    let mut vec = Vec::with_capacity(vals.len());
    for item in vals {
        let Some(f) = item.as_f64() else {
            return Err("non-numeric embedding value".to_string());
        };
        vec.push(f as f32);
    }
    if vec.len() != 768 {
        return Err(format!("unexpected embedding dims {}", vec.len()));
    }
    Ok(l2_normalize(vec))
}

async fn community_run_ai_index(
    db: &Database,
    cfg: &AppConfig,
    rctx: &RequestContext,
    env_file: Option<&Path>,
) {
    let has_ai: bool = sqlx::query_scalar(
        "SELECT to_regclass('community.embedding_queue') IS NOT NULL",
    )
    .fetch_one(db.pool())
    .await
    .unwrap_or(false);
    if !has_ai {
        return;
    }

    let settings = sqlx::query(
        "SELECT external_data_mode, search_enabled FROM community.ai_settings LIMIT 1",
    )
    .fetch_optional(db.pool())
    .await
    .ok()
    .flatten();
    let Some(srow) = settings else {
        return;
    };
    let mode: String = srow.get("external_data_mode");
    let search_enabled: bool = srow.get("search_enabled");
    if mode == "unconfigured" || !search_enabled {
        return;
    }

    let api_key = super::load_env_var_raw(env_file, "GEMINI_API_KEY").unwrap_or_default();
    if !valid_gemini_key(&api_key) {
        return;
    }

    let lock_path = cfg.storage_dir.join("community-ai-index.lock");
    let Ok(Some(_lock)) = acquire_worker_lock(db.pool(), &lock_path, LOCK_COMMUNITY_AI_INDEX).await
    else {
        return;
    };

    let legal_meta = load_legal_docs_config(&cfg.repo_root);
    let ai_overseas_ver = legal_meta
        .versions
        .get("ai_overseas")
        .map(String::as_str)
        .unwrap_or("");

    let queue_rows = sqlx::query(
        "SELECT q.page_id, q.version, p.title, p.plain_text, p.doc_version, p.deleted_at, p.purged_at,
                perm.allowed_by, perm.version AS perm_version
         FROM community.embedding_queue q
         JOIN community.pages p ON p.id = q.page_id
         LEFT JOIN community.ai_page_permissions perm ON perm.page_id = q.page_id
         WHERE q.state = 'pending' AND q.available_at <= now()
         ORDER BY q.available_at ASC, q.page_id ASC
         LIMIT 10",
    )
    .fetch_all(db.pool())
    .await
    .unwrap_or_default();

    for row in queue_rows {
        let page_id: i64 = row.get("page_id");
        let title: String = row.get("title");
        let plain_text: String = row.get("plain_text");
        let doc_version: i32 = row.get("doc_version");
        let deleted_at: Option<DateTime<Utc>> = row.get("deleted_at");
        let purged_at: Option<DateTime<Utc>> = row.get("purged_at");
        let allowed_by: Option<i64> = row.get("allowed_by");
        let perm_version: Option<i32> = row.get("perm_version");

        if deleted_at.is_some() || purged_at.is_some() {
            let _ = sqlx::query("DELETE FROM community.embedding_queue WHERE page_id = $1")
                .bind(page_id)
                .execute(db.pool())
                .await;
            let _ = sqlx::query("DELETE FROM community.page_embeddings WHERE page_id = $1")
                .bind(page_id)
                .execute(db.pool())
                .await;
            continue;
        }

        let Some(actor_uid) = allowed_by else {
            let _ = sqlx::query(
                "UPDATE community.embedding_queue SET state = 'blocked', updated_at = now() WHERE page_id = $1",
            )
            .bind(page_id)
            .execute(db.pool())
            .await;
            continue;
        };

        if perm_version != Some(doc_version) {
            let _ = sqlx::query(
                "UPDATE community.embedding_queue SET state = 'blocked', updated_at = now() WHERE page_id = $1",
            )
            .bind(page_id)
            .execute(db.pool())
            .await;
            continue;
        }

        if !ai_overseas_ver.is_empty()
            && !db.ai_overseas_agreed(actor_uid, ai_overseas_ver).await.unwrap_or(false)
        {
            let _ = sqlx::query(
                "UPDATE community.embedding_queue SET state = 'blocked', updated_at = now() WHERE page_id = $1",
            )
            .bind(page_id)
            .execute(db.pool())
            .await;
            continue;
        }

        let combined = format!("{title}\n{plain_text}");
        let chunks = chunk_text_for_embedding(&combined, 1200);
        let _ = sqlx::query("DELETE FROM community.page_embeddings WHERE page_id = $1")
            .bind(page_id)
            .execute(db.pool())
            .await;

        let mut ok = true;
        for (idx, chunk) in chunks.iter().enumerate() {
            match call_gemini_embed(&api_key, chunk).await {
                Ok(vec) => {
                    if sqlx::query(
                        "INSERT INTO community.page_embeddings (page_id, chunk_no, version, vec)
                         VALUES ($1, $2, $3, $4)",
                    )
                    .bind(page_id)
                    .bind(idx as i32)
                    .bind(doc_version)
                    .bind(&vec)
                    .execute(db.pool())
                    .await
                    .is_err()
                    {
                        ok = false;
                        break;
                    }
                }
                Err(_) => {
                    ok = false;
                    break;
                }
            }
        }

        if ok {
            let _ = sqlx::query(
                "UPDATE community.embedding_queue
                 SET state = 'done', next_chunk = $2, total_chunks = $2, updated_at = now()
                 WHERE page_id = $1",
            )
            .bind(page_id)
            .bind(chunks.len() as i32)
            .execute(db.pool())
            .await;
            let detail = json!({
                "route": "cli:community_automations",
                "page_id": page_id,
                "chunks": chunks.len(),
            });
            let audit_input = AuditInput {
                request_id: rctx.request_id,
                actor_id: Some(actor_uid),
                actor_name: Some("batch:community_ai_index"),
                actor_role: Some("System"),
                action: "ai.request",
                target_type: Some("page"),
                target_id: Some(page_id),
                target_name: Some(&title),
                access_level: None,
                result: "allow",
                reason: None,
                ip: None,
                user_agent: None,
                detail: Some(&detail),
                summary: "배치 이(가) AI 요청을 처리했습니다",
            };
            let _ = db.insert_audit_log(&audit_input, &cfg.audit_log_file).await;
        } else {
            let _ = sqlx::query(
                "UPDATE community.embedding_queue
                 SET available_at = now() + interval '5 minutes', updated_at = now()
                 WHERE page_id = $1",
            )
            .bind(page_id)
            .execute(db.pool())
            .await;
        }
    }
}

pub async fn cmd_community_automations(args: &[String]) -> i32 {
    let env_file = parse_env_file_opt(args);
    let now_raw = super::option_val(args, "--now");

    let (cfg, db) = match super::load_db_and_config(env_file.as_deref()).await {
        Ok(v) => v,
        Err(e) => {
            eprintln!("[community_automations] {e}");
            return super::EXIT_FAIL;
        }
    };

    let now_override = if let Some(raw) = now_raw {
        if !cfg.db_name.starts_with("tbox_stage89_test_") {
            eprintln!("[community_automations] --now is restricted to tbox_stage89_test_* DBs");
            return super::EXIT_BAD_USAGE;
        }
        match DateTime::parse_from_rfc3339(raw) {
            Ok(dt) => Some(dt.with_timezone(&super::kst_offset())),
            Err(e) => {
                eprintln!("[community_automations] invalid --now RFC3339 timestamp: {e}");
                return super::EXIT_BAD_USAGE;
            }
        }
    } else {
        None
    };

    let lock_path = cfg.storage_dir.join("community-automations.lock");
    let lock = match acquire_worker_lock(db.pool(), &lock_path, LOCK_COMMUNITY_AUTOMATIONS).await {
        Ok(Some(l)) => l,
        Ok(None) => {
            println!("[community_automations] already running");
            return super::EXIT_OK;
        }
        Err(e) => {
            eprintln!("[community_automations] lock failed: {e}");
            return super::EXIT_FAIL;
        }
    };

    let cursor_path = cfg.storage_dir.join("community-automations.cursor.json");
    let (cursor_in, queue_first) = if let Ok(raw) = tokio::fs::read_to_string(&cursor_path).await {
        if let Ok(v) = serde_json::from_str::<Value>(&raw) {
            (
                v.get("cursor").and_then(Value::as_i64).unwrap_or(0),
                v.get("queue_first").and_then(Value::as_bool).unwrap_or(true),
            )
        } else {
            (0, true)
        }
    } else {
        (0, true)
    };

    let cstate = CommunityState {
        db: db.clone(),
        config: Arc::new(cfg.clone()),
    };
    let rctx = RequestContext {
        request_id: Uuid::new_v4(),
        client_ip: None,
        user_agent: Some("moa-cli/community-automations".to_string()),
    };

    let (next_cursor, due_count, overdue_count, run_count) = match process_automation_batch(
        &cstate,
        &rctx,
        cursor_in,
        queue_first,
        now_override,
    )
    .await
    {
        Ok(res) => res,
        Err(e) => {
            eprintln!("[community_automations] batch failed: {e}");
            return super::EXIT_FAIL;
        }
    };

    let (hooks_sent, hooks_failed, conn_ok, conn_failed) =
        community_run_integrations(&db, &cfg, &rctx).await;

    println!(
        "Integrations: hooks_sent={hooks_sent} hooks_failed={hooks_failed} connectors_ok={conn_ok} connectors_failed={conn_failed}"
    );
    println!(
        "Processed runs: {run_count} (due={due_count}, overdue={overdue_count}, next_cursor={next_cursor})"
    );

    let cursor_json = json!({
        "cursor": next_cursor,
        "queue_first": !queue_first,
    })
    .to_string();
    if let Err(e) = super::cli_write_private(&cursor_path, &cursor_json) {
        eprintln!("[community_automations] cursor write warning: {e}");
    }

    drop(lock);
    community_run_ai_index(&db, &cfg, &rctx, env_file.as_deref()).await;

    super::EXIT_OK
}

// ─── 7. cmd_assistant_worker (scripts/assistant_worker.php) ──────────────────

struct AssistantRunClaim {
    id: Uuid,
    user_id: i64,
    token_id: Option<i64>,
    status: String,
    provider: String,
    request: Value,
    decision: Option<String>,
}

async fn emit_assistant_event(
    pool: &PgPool,
    run_id: Uuid,
    event_name: &str,
    payload: &Value,
) -> Result<(), String> {
    let mut tx = pool
        .begin()
        .await
        .map_err(|e| format!("event begin tx failed: {e}"))?;
    let seq: i32 = sqlx::query_scalar(
        "UPDATE assistant_runs
         SET event_seq = event_seq + 1, updated_at = clock_timestamp()
         WHERE id = $1
         RETURNING event_seq",
    )
    .bind(run_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| format!("event seq update failed: {e}"))?;

    sqlx::query(
        "INSERT INTO assistant_events (run_id, seq, name, payload, created_at)
         VALUES ($1, $2, $3, $4, clock_timestamp())",
    )
    .bind(run_id)
    .bind(seq)
    .bind(event_name)
    .bind(payload)
    .execute(&mut *tx)
    .await
    .map_err(|e| format!("insert assistant_events failed: {e}"))?;

    tx.commit()
        .await
        .map_err(|e| format!("event commit failed: {e}"))
}

async fn finalize_assistant_failed(
    pool: &PgPool,
    run_id: Uuid,
    worker_id: Option<&str>,
    code: &str,
    message: &str,
) -> Result<(), String> {
    let err_json = json!({ "code": code, "message": message });
    let rows_affected = if let Some(wid) = worker_id {
        sqlx::query(
            "UPDATE assistant_runs
             SET status = 'failed', phase = 'failed', error = $2,
                 worker_id = NULL, lease_expires_at = NULL,
                 finished_at = clock_timestamp(), updated_at = clock_timestamp()
             WHERE id = $1 AND worker_id = $3",
        )
        .bind(run_id)
        .bind(&err_json)
        .bind(wid)
        .execute(pool)
        .await
        .map_err(|e| e.to_string())?
        .rows_affected()
    } else {
        sqlx::query(
            "UPDATE assistant_runs
             SET status = 'failed', phase = 'failed', error = $2,
                 worker_id = NULL, lease_expires_at = NULL,
                 finished_at = clock_timestamp(), updated_at = clock_timestamp()
             WHERE id = $1",
        )
        .bind(run_id)
        .bind(&err_json)
        .execute(pool)
        .await
        .map_err(|e| e.to_string())?
        .rows_affected()
    };
    if rows_affected > 0 {
        let _ = emit_assistant_event(pool, run_id, "run.failed", &err_json).await;
    }
    Ok(())
}

async fn finalize_assistant_cancelled(
    pool: &PgPool,
    run_id: Uuid,
    worker_id: Option<&str>,
) -> Result<(), String> {
    let affected = if let Some(wid) = worker_id {
        sqlx::query(
            "UPDATE assistant_runs
             SET status = 'cancelled', phase = 'cancelled',
                 worker_id = NULL, lease_expires_at = NULL,
                 finished_at = clock_timestamp(), updated_at = clock_timestamp()
             WHERE id = $1 AND worker_id = $2",
        )
        .bind(run_id)
        .bind(wid)
        .execute(pool)
        .await
        .map_err(|e| e.to_string())?
        .rows_affected()
    } else {
        sqlx::query(
            "UPDATE assistant_runs
             SET status = 'cancelled', phase = 'cancelled',
                 worker_id = NULL, lease_expires_at = NULL,
                 finished_at = clock_timestamp(), updated_at = clock_timestamp()
             WHERE id = $1",
        )
        .bind(run_id)
        .execute(pool)
        .await
        .map_err(|e| e.to_string())?
        .rows_affected()
    };
    if affected > 0 {
        let _ = emit_assistant_event(pool, run_id, "run.cancelled", &json!({})).await;
    }
    Ok(())
}

async fn claim_next_assistant_run(
    pool: &PgPool,
    worker_id: &str,
) -> Result<Option<AssistantRunClaim>, String> {
    let mut tx = pool.begin().await.map_err(|e| e.to_string())?;

    // 1) Finalize any cancel_requested run that is unleased or whose lease expired
    if let Some(cancel_id) = sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM assistant_runs
         WHERE status = 'cancel_requested'
           AND (worker_id IS NULL OR lease_expires_at IS NULL OR lease_expires_at < clock_timestamp())
         ORDER BY created_at ASC
         LIMIT 1
         FOR UPDATE SKIP LOCKED",
    )
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| e.to_string())?
    {
        tx.commit().await.map_err(|e| e.to_string())?;
        finalize_assistant_cancelled(pool, cancel_id, None).await?;
        return Ok(Some(AssistantRunClaim {
            id: cancel_id,
            user_id: 0,
            token_id: None,
            status: "cancelled".to_string(),
            provider: String::new(),
            request: json!({}),
            decision: None,
        }));
    }

    // 2) Expire timed-out awaiting_confirmation runs
    if let Some(exp_id) = sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM assistant_runs
         WHERE status = 'awaiting_confirmation'
           AND decision IS NULL
           AND approval_expires_at IS NOT NULL
           AND approval_expires_at < clock_timestamp()
         ORDER BY created_at ASC
         LIMIT 1
         FOR UPDATE SKIP LOCKED",
    )
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| e.to_string())?
    {
        tx.commit().await.map_err(|e| e.to_string())?;
        finalize_assistant_failed(
            pool,
            exp_id,
            None,
            "approval_expired",
            "승인 유효 시간이 지났습니다",
        )
        .await?;
        return Ok(Some(AssistantRunClaim {
            id: exp_id,
            user_id: 0,
            token_id: None,
            status: "failed".to_string(),
            provider: String::new(),
            request: json!({}),
            decision: None,
        }));
    }

    // 3) Exhausted lease recovery
    if let Some(exhaust_id) = sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM assistant_runs
         WHERE status IN ('planning', 'running')
           AND lease_expires_at IS NOT NULL
           AND lease_expires_at < clock_timestamp()
           AND attempts >= $1
         ORDER BY created_at ASC
         LIMIT 1
         FOR UPDATE SKIP LOCKED",
    )
    .bind(ASSISTANT_MAX_ATTEMPTS)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| e.to_string())?
    {
        tx.commit().await.map_err(|e| e.to_string())?;
        finalize_assistant_failed(
            pool,
            exhaust_id,
            None,
            "worker_lease_exhausted",
            "작업 처리 재시도 한도를 초과했습니다",
        )
        .await?;
        return Ok(Some(AssistantRunClaim {
            id: exhaust_id,
            user_id: 0,
            token_id: None,
            status: "failed".to_string(),
            provider: String::new(),
            request: json!({}),
            decision: None,
        }));
    }

    // 4) Claim queued, approved, or recoverable leased run
    let row = sqlx::query(
        "SELECT id, user_id, token_id, status, provider, request, decision
         FROM assistant_runs
         WHERE status = 'queued'
            OR (status = 'awaiting_confirmation' AND decision IN ('approve', 'reject'))
            OR (status IN ('planning', 'running')
                AND lease_expires_at IS NOT NULL
                AND lease_expires_at < clock_timestamp()
                AND attempts < $1)
         ORDER BY created_at ASC
         LIMIT 1
         FOR UPDATE SKIP LOCKED",
    )
    .bind(ASSISTANT_MAX_ATTEMPTS)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| e.to_string())?;

    let Some(r) = row else {
        tx.rollback().await.map_err(|e| e.to_string())?;
        return Ok(None);
    };

    let id: Uuid = r.get("id");
    let user_id: i64 = r.get("user_id");
    let token_id: Option<i64> = r.get("token_id");
    let prev_status: String = r.get("status");
    let provider: String = r.get("provider");
    let request: Value = r.get("request");
    let decision: Option<String> = r.get("decision");

    if prev_status == "awaiting_confirmation" && decision.as_deref() == Some("reject") {
        tx.commit().await.map_err(|e| e.to_string())?;
        finalize_assistant_cancelled(pool, id, None).await?;
        return Ok(Some(AssistantRunClaim {
            id,
            user_id,
            token_id,
            status: "cancelled".to_string(),
            provider,
            request,
            decision,
        }));
    }

    sqlx::query(
        "UPDATE assistant_runs
         SET status = 'planning', phase = 'planning',
             attempts = attempts + 1,
             worker_id = $2,
             lease_expires_at = clock_timestamp() + make_interval(secs => $3),
             started_at = COALESCE(started_at, clock_timestamp()),
             updated_at = clock_timestamp()
         WHERE id = $1",
    )
    .bind(id)
    .bind(worker_id)
    .bind(ASSISTANT_LEASE_SECS)
    .execute(&mut *tx)
    .await
    .map_err(|e| e.to_string())?;

    tx.commit().await.map_err(|e| e.to_string())?;

    Ok(Some(AssistantRunClaim {
        id,
        user_id,
        token_id,
        status: prev_status,
        provider,
        request,
        decision,
    }))
}

async fn revalidate_assistant_gate(
    db: &Database,
    user_id: i64,
    token_id: Option<i64>,
) -> Result<(String, Option<i64>), String> {
    let Some(user) = db
        .find_user_by_id(user_id)
        .await
        .map_err(|e| format!("user lookup failed: {e}"))?
    else {
        return Err("user_not_found".to_string());
    };
    if !user.is_active {
        return Err("user_disabled".to_string());
    }
    if let Some(exp) = user.expires_at {
        if exp <= Utc::now() {
            return Err("user_expired".to_string());
        }
    }
    if next_forced_step(
        &user.role,
        user.must_change_password,
        user.mfa_enabled,
        user.mfa_recovery_required,
    )
    .is_some()
    {
        return Err("user_gate".to_string());
    }
    let has_del: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM account_deletion_requests WHERE user_id = $1 AND status IN ('pending','processed'))",
    )
    .bind(user_id)
    .fetch_one(db.pool())
    .await
    .unwrap_or(false);
    if has_del {
        return Err("user_deletion_pending".to_string());
    }

    if let Some(tid) = token_id {
        let tok_ok: bool = sqlx::query_scalar(
            "SELECT EXISTS(
                SELECT 1 FROM api_tokens
                WHERE id = $1 AND user_id = $2
                  AND revoked_at IS NULL
                  AND expires_at > clock_timestamp()
                  AND scope = 'assistant.run'
            )",
        )
        .bind(tid)
        .bind(user_id)
        .fetch_one(db.pool())
        .await
        .unwrap_or(false);
        if !tok_ok {
            return Err("token_invalid".to_string());
        }
    }

    Ok((user.role, user.team_id))
}

async fn execute_files_search(
    pool: &PgPool,
    user_id: i64,
    user_role: &str,
    user_team_id: Option<i64>,
    args: &Value,
) -> Result<Value, String> {
    let query_text = args
        .get("query")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let limit = args
        .get("limit")
        .and_then(Value::as_i64)
        .unwrap_or(20)
        .clamp(1, 50);
    let like_pat = format!(
        "%{}%",
        query_text
            .replace('\\', "\\\\")
            .replace('%', "\\%")
            .replace('_', "\\_")
    );

    let admin = can_admin(user_role);
    let rows = sqlx::query(
        "SELECT f.public_id, f.access_level, f.scan_status, f.size_bytes, f.created_at
         FROM files f
         LEFT JOIN folders fld ON fld.id = f.folder_id
         WHERE f.deleted_at IS NULL
           AND f.purged_at IS NULL
           AND f.exec_content = false
           AND f.scan_status = 'clean'
           AND (
               $1 = ''
               OR f.original_name ILIKE $2 ESCAPE '\\'
               OR f.description ILIKE $2 ESCAPE '\\'
           )
           AND (
               ($3 AND f.access_level <> 'private')
               OR f.access_level = 'public'
               OR (f.access_level = 'internal' AND $4 <> 'Guest')
               OR (f.access_level = 'team' AND $5::BIGINT IS NOT NULL AND f.team_id = $5)
               OR (f.access_level = 'private' AND f.uploaded_by = $6)
               OR EXISTS (SELECT 1 FROM access_grants ag WHERE ag.file_id = f.id AND ag.user_id = $6)
               OR (f.folder_id IS NOT NULL AND EXISTS (
                   SELECT 1 FROM access_grants ag WHERE ag.folder_id = f.folder_id AND ag.user_id = $6
               ))
               OR (fld.id IS NOT NULL AND fld.access_level = 'private' AND fld.created_by = $6)
           )
         ORDER BY f.created_at DESC, f.id DESC
         LIMIT $7",
    )
    .bind(&query_text)
    .bind(&like_pat)
    .bind(admin)
    .bind(user_role)
    .bind(user_team_id)
    .bind(user_id)
    .bind(limit)
    .fetch_all(pool)
    .await
    .map_err(|e| format!("files.search query failed: {e}"))?;

    let mut items = Vec::with_capacity(rows.len());
    for r in rows {
        let public_id: Uuid = r.get("public_id");
        let access_level: String = r.get("access_level");
        let scan_status: String = r.get("scan_status");
        let size_bytes: i64 = r.get("size_bytes");
        let created_at: DateTime<Utc> = r.get("created_at");
        items.push(json!({
            "file_id": public_id,
            "access_level": access_level,
            "scan_status": scan_status,
            "size_bytes": size_bytes,
            "created_at": created_at.to_rfc3339(),
        }));
    }
    Ok(json!({
        "tool": "files.search",
        "count": items.len(),
        "items": items,
    }))
}

async fn execute_files_evidence(
    pool: &PgPool,
    user_id: i64,
    user_role: &str,
    user_team_id: Option<i64>,
    args: &Value,
) -> Result<Value, String> {
    let raw_id = args
        .get("file_id")
        .or_else(|| args.get("public_id"))
        .and_then(Value::as_str)
        .ok_or_else(|| "missing file_id".to_string())?;
    let file_uuid = Uuid::parse_str(raw_id.trim()).map_err(|_| "invalid file_id".to_string())?;
    let admin = can_admin(user_role);

    let row = sqlx::query(
        "SELECT f.public_id, f.access_level, f.scan_status, f.size_bytes, f.sha256, f.created_at
         FROM files f
         LEFT JOIN folders fld ON fld.id = f.folder_id
         WHERE f.public_id = $1
           AND f.deleted_at IS NULL
           AND f.purged_at IS NULL
           AND f.exec_content = false
           AND f.scan_status = 'clean'
           AND (
               ($2 AND f.access_level <> 'private')
               OR f.access_level = 'public'
               OR (f.access_level = 'internal' AND $3 <> 'Guest')
               OR (f.access_level = 'team' AND $4::BIGINT IS NOT NULL AND f.team_id = $4)
               OR (f.access_level = 'private' AND f.uploaded_by = $5)
               OR EXISTS (SELECT 1 FROM access_grants ag WHERE ag.file_id = f.id AND ag.user_id = $5)
               OR (f.folder_id IS NOT NULL AND EXISTS (
                   SELECT 1 FROM access_grants ag WHERE ag.folder_id = f.folder_id AND ag.user_id = $5
               ))
               OR (fld.id IS NOT NULL AND fld.access_level = 'private' AND fld.created_by = $5)
           )",
    )
    .bind(file_uuid)
    .bind(admin)
    .bind(user_role)
    .bind(user_team_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
    .map_err(|e| format!("files.evidence query failed: {e}"))?;

    let Some(r) = row else {
        return Err("file_not_found_or_denied".to_string());
    };
    let public_id: Uuid = r.get("public_id");
    let access_level: String = r.get("access_level");
    let scan_status: String = r.get("scan_status");
    let size_bytes: i64 = r.get("size_bytes");
    let sha256: String = r.get("sha256");
    let created_at: DateTime<Utc> = r.get("created_at");
    Ok(json!({
        "tool": "files.evidence",
        "file_id": public_id,
        "access_level": access_level,
        "scan_status": scan_status,
        "size_bytes": size_bytes,
        "sha256": sha256,
        "created_at": created_at.to_rfc3339(),
    }))
}

async fn process_claimed_assistant_run(
    db: &Database,
    cfg: &AppConfig,
    env_file: Option<&Path>,
    worker_id: &str,
    claim: AssistantRunClaim,
) -> String {
    if claim.status == "cancelled" || claim.status == "failed" {
        return claim.status;
    }

    let (user_role, user_team_id) =
        match revalidate_assistant_gate(db, claim.user_id, claim.token_id).await {
            Ok(v) => v,
            Err(_) => {
                let _ = finalize_assistant_failed(
                    db.pool(),
                    claim.id,
                    Some(worker_id),
                    "authorization_lost",
                    "실행 권한이 유효하지 않아 중단했습니다",
                )
                .await;
                return "failed".to_string();
            }
        };

    let require_confirm = claim
        .request
        .get("require_confirmation")
        .and_then(Value::as_bool)
        .unwrap_or(false);

    if require_confirm && claim.decision.is_none() {
        let plan = json!({
            "mode": claim.request.get("mode").and_then(Value::as_str).unwrap_or("tool"),
            "tool": claim.request.get("tool").cloned().unwrap_or(Value::Null),
        });
        let plan_hash = sha256_hex(plan.to_string().as_bytes());
        let approval_id = Uuid::new_v4();
        let updated = sqlx::query(
            "UPDATE assistant_runs
             SET status = 'awaiting_confirmation', phase = 'awaiting_confirmation',
                 plan = $3, plan_hash = $4, approval_id = $5,
                 approval_expires_at = clock_timestamp() + interval '15 minutes',
                 worker_id = NULL, lease_expires_at = NULL,
                 updated_at = clock_timestamp()
             WHERE id = $1 AND worker_id = $2",
        )
        .bind(claim.id)
        .bind(worker_id)
        .bind(&plan)
        .bind(&plan_hash)
        .bind(approval_id)
        .execute(db.pool())
        .await
        .map(|r| r.rows_affected())
        .unwrap_or(0);
        if updated > 0 {
            let _ = emit_assistant_event(
                db.pool(),
                claim.id,
                "approval.requested",
                &json!({ "approval_id": approval_id, "plan_hash": plan_hash }),
            )
            .await;
            return "awaiting_confirmation".to_string();
        }
        return "failed".to_string();
    }

    let moved_running = sqlx::query(
        "UPDATE assistant_runs
         SET status = 'running', phase = 'running',
             lease_expires_at = clock_timestamp() + make_interval(secs => $3),
             updated_at = clock_timestamp()
         WHERE id = $1 AND worker_id = $2 AND status <> 'cancel_requested'",
    )
    .bind(claim.id)
    .bind(worker_id)
    .bind(ASSISTANT_LEASE_SECS)
    .execute(db.pool())
    .await
    .map(|r| r.rows_affected())
    .unwrap_or(0);

    if moved_running == 0 {
        let _ = finalize_assistant_cancelled(db.pool(), claim.id, Some(worker_id)).await;
        return "cancelled".to_string();
    }

    let mode = claim
        .request
        .get("mode")
        .and_then(Value::as_str)
        .unwrap_or("tool");

    let exec_result: Result<Value, (&'static str, String)> = if claim.provider == "test" {
        let flag_on = env_truthy(
            super::load_env_var_raw(env_file, "ASSISTANT_TEST_ADAPTER").as_deref(),
        );
        if !flag_on || !cfg.db_name.starts_with("tbox_assistant_test_") {
            Err(("provider_unavailable", "test adapter disabled".to_string()))
        } else {
            let msg = claim
                .request
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("");
            if msg.contains("test-error") {
                Err(("test_adapter_error", "deterministic test adapter error".to_string()))
            } else {
                let reply = format!("test-reply:{msg}");
                let _ = emit_assistant_event(
                    db.pool(),
                    claim.id,
                    "message.delta",
                    &json!({ "delta": reply }),
                )
                .await;
                Ok(json!({ "provider": "test", "message": reply }))
            }
        }
    } else if mode == "tool" {
        let tool_obj = claim.request.get("tool").unwrap_or(&Value::Null);
        let tool_name = tool_obj.get("name").and_then(Value::as_str).unwrap_or("");
        let tool_args = tool_obj.get("arguments").unwrap_or(&Value::Null);
        match tool_name {
            "files.search" => {
                execute_files_search(db.pool(), claim.user_id, &user_role, user_team_id, tool_args)
                    .await
                    .map_err(|e| ("tool_error", e))
            }
            "files.evidence" => {
                execute_files_evidence(db.pool(), claim.user_id, &user_role, user_team_id, tool_args)
                    .await
                    .map_err(|e| ("tool_error", e))
            }
            _ => Err(("unsupported_tool", format!("unsupported tool: {tool_name}"))),
        }
    } else {
        Err(("provider_unavailable", "no inference provider configured".to_string()))
    };

    match exec_result {
        Ok(res_json) => {
            let affected = sqlx::query(
                "UPDATE assistant_runs
                 SET status = 'succeeded', phase = 'succeeded',
                     result = $3,
                     worker_id = NULL, lease_expires_at = NULL,
                     finished_at = clock_timestamp(), updated_at = clock_timestamp()
                 WHERE id = $1 AND worker_id = $2
                   AND lease_expires_at > clock_timestamp()
                   AND status <> 'cancel_requested'",
            )
            .bind(claim.id)
            .bind(worker_id)
            .bind(&res_json)
            .execute(db.pool())
            .await
            .map(|r| r.rows_affected())
            .unwrap_or(0);
            if affected > 0 {
                let _ = emit_assistant_event(db.pool(), claim.id, "run.succeeded", &res_json).await;
                "succeeded".to_string()
            } else {
                let cur_status: Option<String> = sqlx::query_scalar(
                    "SELECT status FROM assistant_runs WHERE id = $1",
                )
                .bind(claim.id)
                .fetch_optional(db.pool())
                .await
                .ok()
                .flatten();
                if cur_status.as_deref() == Some("cancel_requested") {
                    let _ = finalize_assistant_cancelled(db.pool(), claim.id, Some(worker_id)).await;
                    "cancelled".to_string()
                } else {
                    cur_status.unwrap_or_else(|| "failed".to_string())
                }
            }
        }
        Err((code, msg)) => {
            let _ = finalize_assistant_failed(db.pool(), claim.id, Some(worker_id), code, &msg).await;
            "failed".to_string()
        }
    }
}

pub async fn cmd_assistant_worker(args: &[String]) -> i32 {
    let env_file = parse_env_file_opt(args);
    let drain = super::has_flag(args, "--drain");
    let once = super::has_flag(args, "--once");

    if drain == once {
        eprintln!("Usage: assistant_worker (--once | --drain) [--env-file <path>]");
        return super::EXIT_MISMATCH;
    }

    let (cfg, db) = match super::load_db_and_config(env_file.as_deref()).await {
        Ok(v) => v,
        Err(e) => {
            eprintln!("[assistant_worker] {e}");
            return super::EXIT_FAIL;
        }
    };

    let host = std::env::var("HOSTNAME")
        .or_else(|_| std::env::var("COMPUTERNAME"))
        .unwrap_or_else(|_| "worker".to_string());
    let worker_id = format!("{host}-{}", std::process::id());

    let mut processed = 0usize;
    loop {
        let claim = match claim_next_assistant_run(db.pool(), &worker_id).await {
            Ok(Some(c)) => c,
            Ok(None) => break,
            Err(e) => {
                eprintln!("[assistant_worker] claim failed: {e}");
                return super::EXIT_FAIL;
            }
        };
        let run_id = claim.id;
        let final_status =
            process_claimed_assistant_run(&db, &cfg, env_file.as_deref(), &worker_id, claim).await;
        println!(
            "{}",
            json!({ "run_id": run_id, "status": final_status })
        );
        processed += 1;
        if once {
            break;
        }
    }

    println!("{}", json!({ "processed": processed }));
    super::EXIT_OK
}

// ─── 8. cmd_diagnostics_rollup (scripts/client_diagnostics_rollup.php) ───────

#[derive(FromRow)]
struct DiagEventRow {
    run_id: Uuid,
    app_version: String,
    event: String,
    stage: String,
    status: String,
    error_code: String,
    attempt_kind: String,
    elapsed_ms: i64,
    payload: Value,
}

async fn compute_diagnostics_summary(
    tx: &mut sqlx::Transaction<'_, Postgres>,
    from_kst: DateTime<chrono::FixedOffset>,
    to_kst: DateTime<chrono::FixedOffset>,
) -> Result<Value, sqlx::Error> {
    let rows = sqlx::query_as::<_, DiagEventRow>(
        "SELECT run_id, app_version, event, stage, status, error_code, attempt_kind, elapsed_ms, payload
         FROM public.client_diagnostic_events
         WHERE received_at >= $1 AND received_at < $2
         ORDER BY id ASC",
    )
    .bind(from_kst.with_timezone(&Utc))
    .bind(to_kst.with_timezone(&Utc))
    .fetch_all(&mut **tx)
    .await?;

    struct RunAcc {
        has_start: bool,
        completed: bool,
        failed: bool,
        initial_completed: bool,
        has_resume: bool,
        resume_completed: bool,
        completion_ms: Option<i64>,
    }

    let mut runs: HashMap<Uuid, RunAcc> = HashMap::new();
    let mut cache_reuses: i64 = 0;
    let mut error_counts: HashMap<String, i64> = HashMap::new();
    let mut version_stats: BTreeMap<String, (i64, i64, i64)> = BTreeMap::new();
    let mut stage_stats: BTreeMap<String, (i64, i64)> = BTreeMap::new();
    let mut has_missing_fields = false;
    let mut has_source_invalid = false;

    for r in &rows {
        let acc = runs.entry(r.run_id).or_insert(RunAcc {
            has_start: false,
            completed: false,
            failed: false,
            initial_completed: false,
            has_resume: false,
            resume_completed: false,
            completion_ms: None,
        });
        if r.event == "run_started" {
            acc.has_start = true;
        }
        if r.attempt_kind == "resume" {
            acc.has_resume = true;
        }
        if r.event == "run_completed" {
            acc.completed = true;
            acc.completion_ms = Some(r.elapsed_ms);
            if r.attempt_kind == "initial" {
                acc.initial_completed = true;
            }
            if r.attempt_kind == "resume" {
                acc.resume_completed = true;
            }
        }
        if r.event == "run_failed" {
            acc.failed = true;
        }
        if r.event == "cache_reused" || r.event == "checkpoint_reused" {
            cache_reuses += 1;
        }
        if !r.error_code.is_empty() {
            *error_counts.entry(r.error_code.clone()).or_insert(0) += 1;
            if r.error_code == "source_numbers_invalid" {
                has_source_invalid = true;
            }
        }
        if r.payload.get("missing_fields").is_some() {
            has_missing_fields = true;
        }

        let ve = version_stats.entry(r.app_version.clone()).or_insert((0, 0, 0));
        ve.0 += 1;
        if r.event == "run_completed" {
            ve.1 += 1;
        } else if r.event == "run_failed" {
            ve.2 += 1;
        }

        let se = stage_stats.entry(r.stage.clone()).or_insert((0, 0));
        se.0 += 1;
        if r.status == "failure" {
            se.1 += 1;
        }
    }

    let mut observed_runs: i64 = 0;
    let mut completed_runs: i64 = 0;
    let mut failed_runs: i64 = 0;
    let mut censored_runs: i64 = 0;
    let mut initial_completed_runs: i64 = 0;
    let mut resume_runs: i64 = 0;
    let mut resume_completed_runs: i64 = 0;
    let mut completion_times: Vec<i64> = Vec::new();

    for acc in runs.values() {
        if !acc.has_start {
            censored_runs += 1;
            continue;
        }
        observed_runs += 1;
        if acc.completed {
            completed_runs += 1;
            if let Some(ms) = acc.completion_ms {
                completion_times.push(ms);
            }
            if acc.initial_completed {
                initial_completed_runs += 1;
            }
        } else if acc.failed {
            failed_runs += 1;
        }
        if acc.has_resume {
            resume_runs += 1;
            if acc.resume_completed {
                resume_completed_runs += 1;
            }
        }
    }

    completion_times.sort_unstable();
    let median_completion_ms: Option<i64> = if completion_times.is_empty() {
        None
    } else {
        let mid = completion_times.len() / 2;
        if completion_times.len() % 2 == 1 {
            Some(completion_times[mid])
        } else {
            Some((completion_times[mid - 1] + completion_times[mid]) / 2)
        }
    };

    let first_completion_rate: f64 = if observed_runs > 0 {
        (initial_completed_runs as f64) / (observed_runs as f64)
    } else {
        0.0
    };
    let resume_success_rate: f64 = if resume_runs > 0 {
        (resume_completed_runs as f64) / (resume_runs as f64)
    } else {
        0.0
    };

    let mut top_errors_vec: Vec<(String, i64)> = error_counts.into_iter().collect();
    top_errors_vec.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    top_errors_vec.truncate(10);
    let top_errors: Vec<Value> = top_errors_vec
        .into_iter()
        .map(|(code, count)| json!({ "error_code": code, "count": count }))
        .collect();

    let by_app_version: Vec<Value> = version_stats
        .into_iter()
        .map(|(v, (ev, comp, fail))| {
            json!({ "app_version": v, "events": ev, "completed": comp, "failed": fail })
        })
        .collect();
    let by_stage: Vec<Value> = stage_stats
        .into_iter()
        .map(|(s, (ev, fail))| json!({ "stage": s, "events": ev, "failures": fail }))
        .collect();

    let mut candidates = Vec::new();
    if has_missing_fields {
        candidates.push(json!({
            "kind": "missing_fields",
            "test_target": "test_closing_missing_values",
        }));
    }
    if has_source_invalid {
        candidates.push(json!({
            "kind": "source_numbers_invalid",
            "test_target": "test_closing_source_numbers",
        }));
    }

    Ok(json!({
        "from": from_kst.to_rfc3339(),
        "to": to_kst.to_rfc3339(),
        "total_events": rows.len(),
        "metrics": {
            "observed_runs": observed_runs,
            "completed_runs": completed_runs,
            "failed_runs": failed_runs,
            "censored_runs": censored_runs,
            "first_completion_rate": first_completion_rate,
            "resume_success_rate": resume_success_rate,
            "cache_reuses": cache_reuses,
            "median_completion_ms": median_completion_ms,
        },
        "top_errors": top_errors,
        "by_app_version": by_app_version,
        "by_stage": by_stage,
        "improvement_candidates": candidates,
        "cost": Value::Null,
    }))
}

pub async fn cmd_diagnostics_rollup(args: &[String]) -> i32 {
    let env_file = parse_env_file_opt(args);
    let now_raw = super::option_val(args, "--now");

    let (_, db) = match super::load_db_and_config(env_file.as_deref()).await {
        Ok(v) => v,
        Err(e) => {
            eprintln!("[diagnostics_rollup] {e}");
            return super::EXIT_FAIL;
        }
    };

    let kst = super::kst_offset();
    let now_kst = if let Some(raw) = now_raw {
        match DateTime::parse_from_rfc3339(raw) {
            Ok(dt) => dt.with_timezone(&kst),
            Err(e) => {
                eprintln!("[diagnostics_rollup] invalid --now: {e}");
                return super::EXIT_BAD_USAGE;
            }
        }
    } else {
        Utc::now().with_timezone(&kst)
    };

    let mut tx = match db.pool().begin().await {
        Ok(t) => t,
        Err(e) => {
            eprintln!("[diagnostics_rollup] begin tx failed: {e}");
            return super::EXIT_FAIL;
        }
    };

    let got_lock: bool = sqlx::query_scalar("SELECT pg_try_advisory_xact_lock($1)")
        .bind(LOCK_DIAGNOSTICS_ROLLUP)
        .fetch_one(&mut *tx)
        .await
        .unwrap_or(false);

    if !got_lock {
        let _ = tx.rollback().await;
        println!("{}", json!({ "ok": true, "created": [], "busy": true }));
        return super::EXIT_OK;
    }

    let policy = sqlx::query(
        "SELECT retention_days, daily_enabled, weekly_enabled, daily_hour, weekly_weekday
         FROM public.client_diagnostic_policy
         WHERE singleton = true",
    )
    .fetch_optional(&mut *tx)
    .await
    .ok()
    .flatten();

    let (retention_days, daily_enabled, weekly_enabled, daily_hour, weekly_weekday) =
        if let Some(p) = policy {
            (
                p.get::<i32, _>("retention_days"),
                p.get::<bool, _>("daily_enabled"),
                p.get::<bool, _>("weekly_enabled"),
                p.get::<i32, _>("daily_hour"),
                p.get::<i32, _>("weekly_weekday"),
            )
        } else {
            (30, true, true, 2, 1)
        };

    // Retention purge relative to now_kst
    if let Err(e) = sqlx::query(
        "DELETE FROM public.client_diagnostic_events
         WHERE received_at < $1 - make_interval(days => $2)",
    )
    .bind(now_kst.with_timezone(&Utc))
    .bind(retention_days)
    .execute(&mut *tx)
    .await
    {
        let _ = tx.rollback().await;
        eprintln!("[diagnostics_rollup] event retention delete failed: {e}");
        return super::EXIT_FAIL;
    }

    if let Err(e) = sqlx::query(
        "DELETE FROM public.client_diagnostic_rollups
         WHERE created_at < $1 - interval '30 days'",
    )
    .bind(now_kst.with_timezone(&Utc))
    .execute(&mut *tx)
    .await
    {
        let _ = tx.rollback().await;
        eprintln!("[diagnostics_rollup] rollup retention delete failed: {e}");
        return super::EXIT_FAIL;
    }

    let mut created: Vec<&'static str> = Vec::new();
    let hour = now_kst.hour() as i32;
    let iso_weekday = now_kst.weekday().number_from_monday() as i32;

    if hour >= daily_hour {
        let today: NaiveDate = now_kst.date_naive();
        let today_midnight = kst
            .from_local_datetime(&today.and_hms_opt(0, 0, 0).expect("valid midnight"))
            .earliest()
            .expect("fixed offset");

        let mut windows: Vec<(&'static str, NaiveDate, NaiveDate)> = Vec::new();
        if daily_enabled {
            let yday = today - ChronoDuration::days(1);
            windows.push(("day", yday, today));
        }
        if weekly_enabled && iso_weekday == weekly_weekday {
            let week_start = today - ChronoDuration::days(7);
            windows.push(("week", week_start, today));
        }

        for (kind, p_start, p_end) in windows {
            let exists: bool = sqlx::query_scalar(
                "SELECT EXISTS(
                    SELECT 1 FROM public.client_diagnostic_rollups
                    WHERE kind = $1 AND period_start = $2
                )",
            )
            .bind(kind)
            .bind(p_start)
            .fetch_one(&mut *tx)
            .await
            .unwrap_or(false);

            if exists {
                continue;
            }

            let from_kst = kst
                .from_local_datetime(&p_start.and_hms_opt(0, 0, 0).expect("valid midnight"))
                .earliest()
                .expect("fixed offset");
            let summary = match compute_diagnostics_summary(&mut tx, from_kst, today_midnight).await
            {
                Ok(s) => s,
                Err(e) => {
                    let _ = tx.rollback().await;
                    eprintln!("[diagnostics_rollup] summary compute failed: {e}");
                    return super::EXIT_FAIL;
                }
            };

            let inserted = sqlx::query(
                "INSERT INTO public.client_diagnostic_rollups
                    (kind, period_start, period_end, summary)
                 VALUES ($1, $2, $3, $4)
                 ON CONFLICT (kind, period_start) DO NOTHING",
            )
            .bind(kind)
            .bind(p_start)
            .bind(p_end)
            .bind(&summary)
            .execute(&mut *tx)
            .await;

            match inserted {
                Ok(res) => {
                    if res.rows_affected() > 0 {
                        created.push(kind);
                    }
                }
                Err(e) => {
                    let _ = tx.rollback().await;
                    eprintln!("[diagnostics_rollup] insert rollup failed: {e}");
                    return super::EXIT_FAIL;
                }
            }
        }
    }

    if let Err(e) = tx.commit().await {
        eprintln!("[diagnostics_rollup] commit failed: {e}");
        return super::EXIT_FAIL;
    }

    println!(
        "{}",
        json!({ "ok": true, "created": created, "busy": false })
    );
    super::EXIT_OK
}

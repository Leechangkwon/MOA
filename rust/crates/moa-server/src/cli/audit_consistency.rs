use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, OpenOptions};
use std::io::{BufReader, Read, Write};
use std::path::{Path, PathBuf};

use chrono::{Datelike, Duration, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use sqlx::FromRow;
use uuid::Uuid;

use moa_core::security::{constant_time_eq, sha256_hex};
use moa_core::storage::is_valid_stored_name;
use moa_core::AppConfig;
use moa_db::Database;

use super::*;

const MISMATCH_DETAIL_LIMIT: usize = 50;

const CHAIN_DEFAULT_FILE: &str = "/var/lib/tbox-v2/audit-chain.txt";
const CHAIN_GENESIS: &str = "0000000000000000000000000000000000000000000000000000000000000000";
const CHAIN_SELF_MARK: &str = "\"route\":\"cli:audit_chain.php\"";
const CHAIN_EMPTY_FILE_HASH: &str =
    "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
const WHITEBOARD_ZERO_HASH: &str =
    "0000000000000000000000000000000000000000000000000000000000000000";

const ACTOR_ANONYMOUS: &str = "(로그인 전)";
const VALUE_UNKNOWN: &str = "?";
const SUMMARY_MAX_CHARS: usize = 1000;
const VALUE_MAX_CHARS: usize = 500;

const FORBIDDEN_DETAIL_KEYS: &[&str] = &[
    "password",
    "passwd",
    "pass",
    "token",
    "cookie",
    "secret",
    "authorization",
    "session",
    "hash",
    "csrf",
    "api_key",
    "otp",
    "mfa",
];

const ALLOWED_DETAIL_KEYS: &[&str] = &[
    "diag_received",
    "diag_duplicate",
    "diag_deleted",
    "diag_policy",
    "member_id",
    "role_before",
    "role_after",
    "record_id",
    "format",
    "tree",
    "pages",
    "skipped",
    "bytes",
    "page_ids",
    "automation_id",
    "run_id",
    "automations",
    "procedure_count",
    "suggestion_id",
    "sessions_revoked",
    "temp_password_issued",
    "forced",
    "next",
    "preview_kind",
    "part",
    "window_minutes",
    "chain_hash",
    "resealed_from_hash",
    "resealed_from_lines",
    "resealed_from_bytes",
    "cookie_hops",
    "share_id",
    "issued_by",
    "remaining",
    "expires_at",
    "max_downloads",
    "sensitive",
    "otp_verified",
    "exec_ack",
    "exec_entry_count",
    "exec_entries",
    "kind",
    "target_id",
    "file_id",
    "sha256",
    "rows",
    "updated",
    "version",
    "why",
    "lines",
    "added",
    "shared",
    "hops",
    "source_url",
    "provider",
    "needs_login",
    "auth",
    "prop",
    "from_value",
    "to_value",
    "token_kind",
    "token_id",
    "token_name",
    "token_scope",
    "page_title",
    "doc_version",
    "block_count",
    "error_path",
    "parent_title",
    "cascaded",
    "visibility_from",
    "visibility_to",
    "restored_from",
    "moved_to_root",
    "share_user",
    "share_level",
    "share_from",
    "from_user",
    "to_user",
    "page_count",
    "kept_level",
    "credential_no",
    "credential_label",
    "device_hint",
    "backed_up",
    "credentials_revoked",
    "run_status",
];

// ─── Shared Audit & Alert Helpers ────────────────────────────────────────────

#[derive(Serialize)]
struct AuditLogFileRecord<'a> {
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
    user_agent: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    detail: Option<&'a Value>,
    summary: &'a str,
}

fn is_forbidden_detail_key(key: &str) -> bool {
    let lower = key.to_ascii_lowercase();
    if ALLOWED_DETAIL_KEYS.iter().any(|&a| a == lower) {
        return false;
    }
    FORBIDDEN_DETAIL_KEYS.iter().any(|&bad| lower.contains(bad))
}

fn cut_chars(s: &str, max_chars: usize) -> String {
    let mut chars = s.chars();
    let collected: String = chars.by_ref().take(max_chars).collect();
    collected
}

fn scrub_value(v: &Value, depth: usize) -> Value {
    if depth > 4 {
        return json!({ "_": "[깊이 초과]" });
    }
    match v {
        Value::Object(map) => {
            let mut out = Map::new();
            for (k, val) in map {
                if is_forbidden_detail_key(k) {
                    out.insert(k.clone(), Value::String("[제거됨]".to_string()));
                } else {
                    out.insert(k.clone(), scrub_value(val, depth + 1));
                }
            }
            Value::Object(out)
        }
        Value::Array(arr) => {
            let mut out = Vec::with_capacity(arr.len());
            for item in arr {
                out.push(scrub_value(item, depth + 1));
            }
            Value::Array(out)
        }
        Value::String(s) => Value::String(cut_chars(s, VALUE_MAX_CHARS)),
        Value::Null | Value::Bool(_) | Value::Number(_) => v.clone(),
    }
}

fn summary_template(action: &str, result: &str, reason: Option<&str>) -> Option<&'static str> {
    let key = match reason {
        Some(r) => format!("{action}|{result}|{r}"),
        None => format!("{action}|{result}"),
    };
    let tmpl = match key.as_str() {
        "file.purge|allow" => {
            "휴지통에 30일 넘게 있던 {level} 등급 파일 「{target}」 을(를) 배치가 영구 삭제했습니다"
        }
        "file.purge|error|purge_failed" => {
            "휴지통 파일 「{target}」 영구 삭제 중 오류가 나서 건너뛰었습니다 (점검 필요)"
        }
        "file.scan|allow" => "배치가 파일 「{target}」 을(를) 검사했습니다 — 이상 없음",
        "file.scan|deny|infected" => {
            "배치가 파일 「{target}」 에서 악성코드를 발견해 격리했습니다"
        }
        "file.scan|error|scan_failed" => {
            "파일 「{target}」 검사 중 오류가 나서 다음 실행에 다시 시도합니다"
        }
        "backup.run|allow" => "백업이 완료되었습니다 (대상·산출물·검증값은 상세 기록)",
        "backup.run|error|backup_failed" => {
            "백업이 실패했습니다 (사유는 상세 기록·app.log) — 2회 연속이면 경보 AL-8"
        }
        "backup.restore|allow" => {
            "{actor} 이(가) 백업에서 복구를 실행했습니다 (대상 시점·범위는 상세 기록)"
        }
        "backup.restore|error|restore_failed" => {
            "백업 복구가 실패해 되돌렸습니다 (단계는 상세 기록)"
        }
        "audit.integrity|allow" => "정합성·무결성 점검을 마쳤습니다 (검사 건수·불일치 0)",
        "audit.integrity|error|mismatch" => {
            "정합성·무결성 점검에서 불일치가 발견되었습니다 (목록은 상세 기록) — 경보 AL-6"
        }
        "audit.chain_trim|allow" => {
            "감사 로그 해시 체인에서 3년이 지난 날을 접고 검증 시작점을 옮겼습니다 (시작점은 상세 기록)"
        }
        "alert.raised|allow" => {
            "경보 {target} 조건이 충족되어 알림을 보냈습니다 (근거는 상세 기록)"
        }
        _ => return None,
    };
    Some(tmpl)
}

fn render_summary(
    action: &str,
    result: &str,
    reason: Option<&str>,
    target_name: Option<&str>,
    access_level: Option<&str>,
) -> Result<String, String> {
    let tmpl = summary_template(action, result, reason).ok_or_else(|| {
        let key = match reason {
            Some(r) => format!("{action}|{result}|{r}"),
            None => format!("{action}|{result}"),
        };
        format!("감사 로그 요약 문장 틀이 없습니다: {key}")
    })?;
    let target = target_name.unwrap_or(VALUE_UNKNOWN);
    let level = access_level.unwrap_or(VALUE_UNKNOWN);

    // Single-pass replacement matching PHP strtr() so placeholders inside values are never re-expanded.
    let mut out = String::with_capacity(tmpl.len());
    let mut rest = tmpl;
    while !rest.is_empty() {
        if let Some(after) = rest.strip_prefix("{actor}") {
            out.push_str(ACTOR_ANONYMOUS);
            rest = after;
        } else if let Some(after) = rest.strip_prefix("{target}") {
            out.push_str(target);
            rest = after;
        } else if let Some(after) = rest.strip_prefix("{level}") {
            out.push_str(level);
            rest = after;
        } else if let Some(ch) = rest.chars().next() {
            out.push(ch);
            rest = &rest[ch.len_utf8()..];
        } else {
            break;
        }
    }
    Ok(cut_chars(&out, SUMMARY_MAX_CHARS))
}

fn is_effective_root() -> bool {
    let Ok(raw) = fs::read_to_string("/proc/self/status") else {
        return false;
    };
    for line in raw.lines() {
        if let Some(rest) = line.strip_prefix("Uid:") {
            if let Some(eff) = rest.split_whitespace().nth(1) {
                return eff == "0";
            }
        }
    }
    false
}

fn append_audit_file_line(path: &Path, line: &str) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
        #[cfg(target_os = "linux")]
        const O_NOFOLLOW_FLAG: i32 = 0o400000;
        #[cfg(not(target_os = "linux"))]
        const O_NOFOLLOW_FLAG: i32 = 0;

        let root_cli = is_effective_root();
        match fs::symlink_metadata(path) {
            Ok(lmeta) => {
                if lmeta.file_type().is_symlink() || !lmeta.file_type().is_file() {
                    return Err(format!(
                        "덧붙일 경로가 보통 파일이 아닙니다(링크·폴더 등) — 쓰지 않습니다: {}",
                        path.display()
                    ));
                }
                if lmeta.nlink() != 1 {
                    return Err(format!(
                        "덧붙일 파일의 하드 링크가 하나가 아닙니다 — 쓰지 않습니다: {}",
                        path.display()
                    ));
                }
                let mut f = OpenOptions::new()
                    .write(true)
                    .append(true)
                    .custom_flags(O_NOFOLLOW_FLAG)
                    .open(path)
                    .map_err(|e| format!("덧붙일 파일을 열 수 없습니다({}): {e}", path.display()))?;
                let fmeta = f
                    .metadata()
                    .map_err(|e| format!("파일 stat 실패({}): {e}", path.display()))?;
                if !fmeta.file_type().is_file()
                    || fmeta.dev() != lmeta.dev()
                    || fmeta.ino() != lmeta.ino()
                {
                    return Err(format!(
                        "덧붙일 경로가 연 파일과 다릅니다(링크로 바뀌었나) — 쓰지 않습니다: {}",
                        path.display()
                    ));
                }
                f.write_all(line.as_bytes())
                    .and_then(|_| f.flush())
                    .map_err(|e| format!("덧붙일 파일에 쓸 수 없습니다({}): {e}", path.display()))?;
                return Ok(());
            }
            Err(_) => {
                if root_cli {
                    return Err(format!(
                        "덧붙일 파일이 없습니다(만들지 않는다): {}",
                        path.display()
                    ));
                }
                if let Some(parent) = path.parent() {
                    let _ = fs::create_dir_all(parent);
                }
                let mut f = OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .custom_flags(O_NOFOLLOW_FLAG)
                    .mode(0o640)
                    .open(path)
                    .map_err(|e| format!("감사 로그 파일 생성 실패({}): {e}", path.display()))?;
                f.write_all(line.as_bytes())
                    .and_then(|_| f.flush())
                    .map_err(|e| format!("감사 로그 파일 쓰기 실패({}): {e}", path.display()))?;
                let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o640));
                return Ok(());
            }
        }
    }
    #[cfg(not(unix))]
    {
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let mut f = OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .map_err(|e| format!("감사 로그 파일 열기 실패({}): {e}", path.display()))?;
        f.write_all(line.as_bytes())
            .and_then(|_| f.flush())
            .map_err(|e| format!("감사 로그 파일 쓰기 실패({}): {e}", path.display()))?;
        Ok(())
    }
}

#[allow(clippy::too_many_arguments)]
async fn write_cli_audit(
    db: &Database,
    cfg: &AppConfig,
    request_id: Uuid,
    route: &str,
    action: &str,
    result: &str,
    reason: Option<&str>,
    target_type: Option<&str>,
    target_id: Option<i64>,
    target_name: Option<&str>,
    access_level: Option<&str>,
    raw_detail: Option<Value>,
    summary_override: Option<&str>,
) -> Result<(), String> {
    let clean_target_name = target_name.map(|s| cut_chars(s, VALUE_MAX_CHARS));
    let clean_access_level = access_level.map(|s| cut_chars(s, VALUE_MAX_CHARS));
    let clean_target_type = target_type.map(|s| cut_chars(s, VALUE_MAX_CHARS));

    let computed_summary = render_summary(
        action,
        result,
        reason,
        clean_target_name.as_deref(),
        clean_access_level.as_deref(),
    )?;
    let summary = match summary_override {
        Some(s) if !s.trim().is_empty() => cut_chars(s, SUMMARY_MAX_CHARS),
        _ => computed_summary,
    };

    let mut detail_map = match raw_detail {
        Some(Value::Object(m)) => match scrub_value(&Value::Object(m), 0) {
            Value::Object(clean) => clean,
            _ => Map::new(),
        },
        _ => Map::new(),
    };
    detail_map.insert("route".to_string(), Value::String(route.to_string()));
    let detail_val = Value::Object(detail_map);

    sqlx::query(
        "INSERT INTO audit_logs \
         (request_id, actor_id, actor_name, actor_role, action, target_type, target_id, \
          target_name, access_level, result, reason, ip, user_agent, detail, summary) \
         VALUES ($1, NULL, NULL, NULL, $2, $3, $4, $5, $6, $7, $8, NULL, NULL, $9, $10)",
    )
    .bind(request_id)
    .bind(action)
    .bind(clean_target_type.as_deref())
    .bind(target_id)
    .bind(clean_target_name.as_deref())
    .bind(clean_access_level.as_deref())
    .bind(result)
    .bind(reason)
    .bind(&detail_val)
    .bind(&summary)
    .execute(db.pool())
    .await
    .map_err(|e| format!("감사 DB 기록 실패: {e}"))?;

    let happened_at = Utc::now().with_timezone(&kst_offset()).to_rfc3339();
    let rec = AuditLogFileRecord {
        happened_at,
        request_id: request_id.to_string(),
        actor_id: None,
        actor_name: None,
        actor_role: None,
        action,
        target_type: clean_target_type.as_deref(),
        target_id,
        target_name: clean_target_name.as_deref(),
        access_level: clean_access_level.as_deref(),
        result,
        reason,
        ip: None,
        user_agent: None,
        detail: Some(&detail_val),
        summary: &summary,
    };
    let json_line = serde_json::to_string(&rec)
        .map_err(|e| format!("감사 로그 직렬화 실패: {e}"))?;
    let line_nl = format!("{json_line}\n");

    if let Err(err) = append_audit_file_line(&cfg.audit_log_file, &line_nl) {
        if is_effective_root() {
            eprintln!("[경고] 감사 파일 사본에 쓰지 못했다 — DB 감사 행은 남았다({action}): {err}");
        } else {
            return Err(format!("감사 로그 파일에 기록할 수 없습니다: {err}"));
        }
    }
    Ok(())
}

async fn raise_alert_al6(
    db: &Database,
    cfg: &AppConfig,
    explicit_env: Option<&Path>,
    request_id: Uuid,
    route: &str,
    evidence: Value,
) -> Result<(), String> {
    let origin = "system";
    let rule = "AL-6";
    let rule_text = evidence
        .get("rule_text")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or(rule);
    let title = rule_text;

    let dispatch = match load_env_var_raw(explicit_env, "ALERT_COMMAND") {
        Some(v) if !v.is_empty() => "configured_not_sent",
        _ => "log_only",
    };

    let alert_obj = json!({
        "raised_at": Utc::now().with_timezone(&kst_offset()).to_rfc3339(),
        "rule": rule,
        "evidence": evidence,
        "dispatch": dispatch,
        "request_id": request_id.to_string(),
        "origin": origin,
        "title": title,
    });
    let line = serde_json::to_string(&alert_obj)
        .map_err(|e| format!("경보를 직렬화할 수 없습니다: {e}"))?;

    let alerts_path = cfg
        .audit_log_file
        .parent()
        .unwrap_or_else(|| Path::new("/var/log/tbox-v2"))
        .join("alerts.log");

    let mut alerts_log_failed = false;
    if let Err(err) = cli_append_line(&alerts_path, &format!("{line}\n"), 0o644) {
        alerts_log_failed = true;
        eprintln!("[경고] 경보 로그에 쓰지 못했다 — 감사 행만 남긴다({rule}): {err}");
    }

    let mut detail = Map::new();
    detail.insert("rule".to_string(), Value::String(rule.to_string()));
    detail.insert("evidence".to_string(), evidence);
    detail.insert("origin".to_string(), Value::String(origin.to_string()));
    if alerts_log_failed {
        detail.insert("alerts_log_failed".to_string(), Value::Bool(true));
    }

    write_cli_audit(
        db,
        cfg,
        request_id,
        route,
        "alert.raised",
        "allow",
        None,
        Some("system"),
        None,
        Some(rule),
        None,
        Some(Value::Object(detail)),
        None,
    )
    .await
}

fn sha256_file_hex(path: &Path) -> Result<String, String> {
    let file = fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut reader = BufReader::new(file);
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 65536];
    loop {
        let n = reader
            .read(&mut buf)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex::encode(hasher.finalize()))
}

// ─── 1. consistency_check.php ────────────────────────────────────────────────

#[derive(FromRow)]
struct ConsistencyDbRow {
    id: i64,
    stored_name: String,
    sha256: String,
    scan_status: String,
    alive: bool,
    purged: bool,
}

#[derive(Clone)]
struct CheckRow {
    id: i64,
    sha256: String,
    scan_status: String,
    alive: bool,
    purged: bool,
}

#[derive(Clone, Serialize)]
struct MismatchItem {
    kind: String,
    stored_name: String,
    file_id: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    area: Option<String>,
}

struct CompareResult {
    mismatches: Vec<MismatchItem>,
    trash_missing: Vec<String>,
    trash_quarantine_missing: Vec<String>,
    quarantined: usize,
    checked: usize,
}

fn is_storage_runtime_artifact(base: &Path, path: &Path, name: &str) -> bool {
    path.parent() == Some(base)
        && matches!(
            name,
            "community-automations.cursor.json"
                | "community-automations.lock"
                | "community-ai-index.lock"
                | "alerts-state.json"
        )
}

fn walk_storage_files(
    base: &Path,
    dir: &Path,
    skip_special_dirs: bool,
    out: &mut Vec<(PathBuf, String)>,
) -> Result<(), String> {
    let entries =
        fs::read_dir(dir).map_err(|e| format!("디렉터리 읽기 실패({}): {e}", dir.display()))?;
    for entry_res in entries {
        let entry = match entry_res {
            Ok(e) => e,
            Err(_) => continue,
        };
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if skip_special_dirs && dir == base && matches!(name.as_str(), "private-ai" | "attachments")
        {
            continue;
        }
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_dir() {
            walk_storage_files(base, &path, skip_special_dirs, out)?;
        } else if path.is_file() {
            if skip_special_dirs && is_storage_runtime_artifact(base, &path, &name) {
                continue;
            }
            out.push((path, name));
        }
    }
    Ok(())
}

fn compare_rows<F>(
    rows: &BTreeMap<String, CheckRow>,
    bytes_at: F,
    in_quarantine: &BTreeMap<String, PathBuf>,
    area: Option<&str>,
) -> CompareResult
where
    F: Fn(&str) -> Option<PathBuf>,
{
    let mut out = CompareResult {
        mismatches: Vec::new(),
        trash_missing: Vec::new(),
        trash_quarantine_missing: Vec::new(),
        quarantined: 0,
        checked: 0,
    };
    let area_owned = area.map(ToOwned::to_owned);

    for (stored, r) in rows {
        if r.purged {
            continue;
        }
        let disk_path = bytes_at(stored);
        let exists = disk_path.is_some();

        if r.scan_status == "infected" {
            let in_q = in_quarantine.get(stored);
            if !r.alive {
                if in_q.is_none() {
                    out.trash_quarantine_missing.push(stored.clone());
                }
                continue;
            }
            out.checked += 1;
            if exists {
                out.mismatches.push(MismatchItem {
                    kind: "infected_in_storage".to_string(),
                    stored_name: stored.clone(),
                    file_id: Some(r.id),
                    area: area_owned.clone(),
                });
                continue;
            }
            let Some(q_path) = in_q else {
                out.mismatches.push(MismatchItem {
                    kind: "quarantine_missing".to_string(),
                    stored_name: stored.clone(),
                    file_id: Some(r.id),
                    area: area_owned.clone(),
                });
                continue;
            };
            match sha256_file_hex(q_path) {
                Err(_) => {
                    out.mismatches.push(MismatchItem {
                        kind: "quarantine_unreadable".to_string(),
                        stored_name: stored.clone(),
                        file_id: Some(r.id),
                        area: area_owned.clone(),
                    });
                    continue;
                }
                Ok(actual_q) => {
                    if !constant_time_eq(r.sha256.trim(), &actual_q) {
                        out.mismatches.push(MismatchItem {
                            kind: "quarantine_hash_mismatch".to_string(),
                            stored_name: stored.clone(),
                            file_id: Some(r.id),
                            area: area_owned.clone(),
                        });
                        continue;
                    }
                }
            }
            out.quarantined += 1;
            continue;
        }

        if r.alive {
            out.checked += 1;
            let Some(path) = disk_path else {
                out.mismatches.push(MismatchItem {
                    kind: "missing".to_string(),
                    stored_name: stored.clone(),
                    file_id: Some(r.id),
                    area: area_owned.clone(),
                });
                continue;
            };
            match sha256_file_hex(&path) {
                Err(_) => {
                    out.mismatches.push(MismatchItem {
                        kind: "unreadable".to_string(),
                        stored_name: stored.clone(),
                        file_id: Some(r.id),
                        area: area_owned.clone(),
                    });
                }
                Ok(actual) => {
                    if !constant_time_eq(r.sha256.trim(), &actual) {
                        out.mismatches.push(MismatchItem {
                            kind: "hash_mismatch".to_string(),
                            stored_name: stored.clone(),
                            file_id: Some(r.id),
                            area: area_owned.clone(),
                        });
                    }
                }
            }
            continue;
        }

        if !exists {
            out.trash_missing.push(stored.clone());
        }
    }

    out
}

pub async fn cmd_consistency_check(args: &[String]) -> i32 {
    let strict = has_flag(args, "strict");
    let quiet = has_flag(args, "quiet");
    let env_file = option_val(args, "env-file").map(Path::new);
    let route = "cli:consistency_check.php";
    let request_id = Uuid::new_v4();

    let (cfg, db) = match load_db_and_config(env_file).await {
        Ok(v) => v,
        Err(e) => {
            eprintln!("[실패] {route}: {e}");
            return EXIT_FAIL;
        }
    };

    let base = match fs::canonicalize(&cfg.storage_dir) {
        Ok(p) if p.is_dir() => p,
        _ => {
            eprintln!("[실패] {route}: 저장소 디렉터리를 찾을 수 없습니다");
            return EXIT_FAIL;
        }
    };
    let quarantine_dir = cli_quarantine_dir(&cfg);

    let file_rows = match sqlx::query_as::<_, ConsistencyDbRow>(
        "SELECT id, stored_name, sha256, COALESCE(scan_status, '') AS scan_status, \
                (deleted_at IS NULL) AS alive, (purged_at IS NOT NULL) AS purged \
           FROM files",
    )
    .fetch_all(db.pool())
    .await
    {
        Ok(r) => r,
        Err(e) => {
            eprintln!("[실패] {route}: files 조회 실패: {e}");
            return EXIT_FAIL;
        }
    };

    let mut by_stored: BTreeMap<String, CheckRow> = BTreeMap::new();
    for r in file_rows {
        by_stored.insert(
            r.stored_name,
            CheckRow {
                id: r.id,
                sha256: r.sha256,
                scan_status: r.scan_status,
                alive: r.alive,
                purged: r.purged,
            },
        );
    }

    let memory_ready: bool = sqlx::query_scalar(
        "SELECT to_regclass('community.memory_media') IS NOT NULL",
    )
    .fetch_one(db.pool())
    .await
    .unwrap_or(false);

    if memory_ready {
        let mem_rows = match sqlx::query_as::<_, ConsistencyDbRow>(
            "SELECT 0::bigint AS id, m.id::text AS stored_name, m.sha256, 'clean'::text AS scan_status, \
                    (p.deleted_at IS NULL) AS alive, false AS purged \
               FROM community.memory_media m \
               LEFT JOIN community.memory_posts p ON p.id = m.post_id",
        )
        .fetch_all(db.pool())
        .await
        {
            Ok(r) => r,
            Err(e) => {
                eprintln!("[실패] {route}: memory_media 조회 실패: {e}");
                return EXIT_FAIL;
            }
        };
        for r in mem_rows {
            by_stored.insert(
                r.stored_name,
                CheckRow {
                    id: r.id,
                    sha256: r.sha256,
                    scan_status: r.scan_status,
                    alive: r.alive,
                    purged: r.purged,
                },
            );
        }
    }

    let att_ready: bool = sqlx::query_scalar(
        "SELECT to_regclass('community.page_attachments') IS NOT NULL",
    )
    .fetch_one(db.pool())
    .await
    .unwrap_or(false);

    let mut att_by_stored: BTreeMap<String, CheckRow> = BTreeMap::new();
    if att_ready {
        let att_rows = match sqlx::query_as::<_, ConsistencyDbRow>(
            "SELECT a.id, a.stored_name, a.sha256, COALESCE(a.scan_status, '') AS scan_status, \
                    (p.deleted_at IS NULL AND p.purged_at IS NULL) AS alive, false AS purged \
               FROM community.page_attachments a \
               JOIN community.pages p ON p.id = a.page_id",
        )
        .fetch_all(db.pool())
        .await
        {
            Ok(r) => r,
            Err(e) => {
                eprintln!("[실패] {route}: page_attachments 조회 실패: {e}");
                return EXIT_FAIL;
            }
        };
        for r in att_rows {
            att_by_stored.insert(
                r.stored_name,
                CheckRow {
                    id: r.id,
                    sha256: r.sha256,
                    scan_status: r.scan_status,
                    alive: r.alive,
                    purged: r.purged,
                },
            );
        }
    }

    let mut raw_disk = Vec::new();
    if let Err(e) = walk_storage_files(&base, &base, true, &mut raw_disk) {
        eprintln!("[실패] {route}: {e}");
        return EXIT_FAIL;
    }
    let mut on_disk: BTreeMap<String, PathBuf> = BTreeMap::new();
    for (path, name) in raw_disk {
        on_disk.insert(name, path);
    }

    let mut in_quarantine: BTreeMap<String, PathBuf> = BTreeMap::new();
    let quarantine_readable = quarantine_dir.is_dir() && fs::read_dir(&quarantine_dir).is_ok();
    if quarantine_readable {
        if let Ok(entries) = fs::read_dir(&quarantine_dir) {
            for entry in entries.flatten() {
                let p = entry.path();
                if p.is_file() {
                    let name = entry.file_name().to_string_lossy().into_owned();
                    in_quarantine.insert(name, p);
                }
            }
        }
    }

    let att_base = base.join("attachments");
    let mut on_disk_att: BTreeMap<PathBuf, String> = BTreeMap::new();
    if let Ok(meta) = fs::symlink_metadata(&att_base) {
        if !meta.file_type().is_symlink() && meta.is_dir() {
            let mut raw_att = Vec::new();
            if let Err(e) = walk_storage_files(&att_base, &att_base, false, &mut raw_att) {
                eprintln!("[실패] {route}: {e}");
                return EXIT_FAIL;
            }
            for (path, name) in raw_att {
                on_disk_att.insert(path, name);
            }
        }
    }

    let mut att_queued: HashSet<String> = HashSet::new();
    let mut unknown_att_set: HashSet<String> = HashSet::new();
    for name in on_disk_att.values() {
        if !att_by_stored.contains_key(name) && is_valid_stored_name(name) {
            unknown_att_set.insert(name.clone());
        }
    }
    let unknown_att: Vec<String> = unknown_att_set.into_iter().collect();
    if att_ready && !unknown_att.is_empty() {
        let fn_ready: bool = sqlx::query_scalar(
            "SELECT to_regprocedure('community.page_attachment_queued(text[])') IS NOT NULL",
        )
        .fetch_one(db.pool())
        .await
        .unwrap_or(false);
        if fn_ready {
            for chunk in unknown_att.chunks(1000) {
                let chunk_vec: Vec<String> = chunk.to_vec();
                match sqlx::query_scalar::<_, String>(
                    "SELECT n FROM community.page_attachment_queued($1::text[]) AS n",
                )
                .bind(&chunk_vec)
                .fetch_all(db.pool())
                .await
                {
                    Ok(rows) => {
                        for q in rows {
                            att_queued.insert(q);
                        }
                    }
                    Err(e) => {
                        eprintln!("[실패] {route}: page_attachment_queued 조회 실패: {e}");
                        return EXIT_FAIL;
                    }
                }
            }
        }
    }

    let main_res = compare_rows(
        &by_stored,
        |s| on_disk.get(s).cloned(),
        &in_quarantine,
        None,
    );
    let mut mismatches = main_res.mismatches;
    let trash_missing = main_res.trash_missing;
    let mut trash_quarantine_missing = main_res.trash_quarantine_missing;
    let mut quarantined = main_res.quarantined;
    let mut checked = main_res.checked;

    let att_canonical = |s: &str| -> PathBuf {
        let prefix: String = s.chars().take(2).collect();
        att_base.join(prefix).join(s)
    };
    let att_res = compare_rows(
        &att_by_stored,
        |s| {
            let c = att_canonical(s);
            on_disk_att.contains_key(&c).then_some(c)
        },
        &in_quarantine,
        Some("attachments"),
    );
    mismatches.extend(att_res.mismatches);
    let att_trash_missing = att_res.trash_missing;
    trash_quarantine_missing.extend(att_res.trash_quarantine_missing);
    quarantined += att_res.quarantined;
    checked += att_res.checked;

    let mut att_queued_on_disk: usize = 0;
    for (path, name) in &on_disk_att {
        checked += 1;
        let in_place = *path == att_canonical(name);
        if in_place && att_by_stored.contains_key(name) {
            continue;
        }
        if in_place && att_queued.contains(name) {
            att_queued_on_disk += 1;
            continue;
        }
        mismatches.push(MismatchItem {
            kind: "orphan".to_string(),
            stored_name: name.clone(),
            file_id: None,
            area: Some("attachments".to_string()),
        });
    }

    for stored in on_disk.keys() {
        checked += 1;
        match by_stored.get(stored) {
            None => mismatches.push(MismatchItem {
                kind: "orphan".to_string(),
                stored_name: stored.clone(),
                file_id: None,
                area: None,
            }),
            Some(r) if r.purged => mismatches.push(MismatchItem {
                kind: "orphan_purged".to_string(),
                stored_name: stored.clone(),
                file_id: Some(r.id),
                area: None,
            }),
            Some(_) => {}
        }
    }

    let mut quarantine_orphan: usize = 0;
    for stored in in_quarantine.keys() {
        if !by_stored.contains_key(stored) && !att_by_stored.contains_key(stored) {
            quarantine_orphan += 1;
        }
    }

    if !quiet {
        println!(
            "정합성 검사: DB 행 {}개 / 저장소 파일 {}개 / 검사 {}건",
            by_stored.len(),
            on_disk.len(),
            checked
        );
        println!(
            "  불일치 {}건, 휴지통 바이트 없음 {}건(보고만)",
            mismatches.len(),
            trash_missing.len()
        );
        println!(
            "  격리 폴더: 정상 격리 {}건 · 휴지통 감염 격리 없음 {}건(보고만) · 행 없는 격리 파일 {}건(보고만){}",
            quarantined,
            trash_quarantine_missing.len(),
            quarantine_orphan,
            if quarantine_readable {
                ""
            } else {
                " — 격리 폴더를 읽지 못했다(없거나 권한 없음)"
            }
        );
        if att_ready {
            println!(
                "  문서 첨부 구역: 행 {}개 / 저장소 파일 {}개 · 영구 삭제 대기 {}건(고아 아님) · 휴지통 문서 첨부 바이트 없음 {}건(보고만)",
                att_by_stored.len(),
                on_disk_att.len(),
                att_queued_on_disk,
                att_trash_missing.len()
            );
        }
        for m in mismatches.iter().take(MISMATCH_DETAIL_LIMIT) {
            let id_str = m
                .file_id
                .map(|v| v.to_string())
                .unwrap_or_else(|| "-".to_string());
            let area_str = m
                .area
                .as_ref()
                .map(|a| format!(", area={a}"))
                .unwrap_or_default();
            println!("  [{}] {} (file_id={}{})", m.kind, m.stored_name, id_str, area_str);
        }
        if mismatches.len() > MISMATCH_DETAIL_LIMIT {
            println!("  … 외 {}건", mismatches.len() - MISMATCH_DETAIL_LIMIT);
        }
    }

    let mut detail = Map::new();
    detail.insert("checked".to_string(), json!(checked));
    detail.insert("mismatches".to_string(), json!(mismatches.len()));
    detail.insert("db_rows".to_string(), json!(by_stored.len()));
    detail.insert("disk_files".to_string(), json!(on_disk.len()));
    detail.insert("trash_missing".to_string(), json!(trash_missing.len()));
    detail.insert("quarantined".to_string(), json!(quarantined));
    detail.insert("quarantine_orphan".to_string(), json!(quarantine_orphan));
    detail.insert(
        "trash_quarantine_missing".to_string(),
        json!(trash_quarantine_missing.len()),
    );
    detail.insert("quarantine_readable".to_string(), json!(quarantine_readable));
    detail.insert("attachment_rows".to_string(), json!(att_by_stored.len()));
    detail.insert(
        "attachment_disk_files".to_string(),
        json!(on_disk_att.len()),
    );
    detail.insert("attachment_queued".to_string(), json!(att_queued_on_disk));
    detail.insert(
        "attachment_trash_missing".to_string(),
        json!(att_trash_missing.len()),
    );

    if mismatches.is_empty() {
        if let Err(e) = write_cli_audit(
            &db,
            &cfg,
            request_id,
            route,
            "audit.integrity",
            "allow",
            None,
            Some("system"),
            None,
            Some("consistency"),
            None,
            Some(Value::Object(detail)),
            None,
        )
        .await
        {
            eprintln!("[실패] {route}: {e}");
            return EXIT_FAIL;
        }
        println!("결과: 통과 (불일치 0건)");
        return EXIT_OK;
    }

    let mismatch_slice: Vec<MismatchItem> = mismatches
        .iter()
        .take(MISMATCH_DETAIL_LIMIT)
        .cloned()
        .collect();
    detail.insert("mismatches".to_string(), json!(mismatch_slice));
    detail.insert("mismatch_count".to_string(), json!(mismatches.len()));

    if let Err(e) = write_cli_audit(
        &db,
        &cfg,
        request_id,
        route,
        "audit.integrity",
        "error",
        Some("mismatch"),
        Some("system"),
        None,
        Some("consistency"),
        None,
        Some(Value::Object(detail)),
        None,
    )
    .await
    {
        eprintln!("[실패] {route}: {e}");
        return EXIT_FAIL;
    }

    let mut kinds: BTreeMap<String, usize> = BTreeMap::new();
    for m in &mismatches {
        *kinds.entry(m.kind.clone()).or_insert(0) += 1;
    }
    let sample: Vec<&str> = mismatches
        .iter()
        .take(10)
        .map(|m| m.stored_name.as_str())
        .collect();
    let evidence = json!({
        "rule_text": "정합성 검사에서 누락·sha256 불일치·고아 파일 발견",
        "source": "consistency_check",
        "mismatch_count": mismatches.len(),
        "kinds": kinds,
        "sample": sample,
    });
    if let Err(e) = raise_alert_al6(&db, &cfg, env_file, request_id, route, evidence).await {
        eprintln!("[실패] {route}: {e}");
        return EXIT_FAIL;
    }

    eprintln!(
        "결과: 불일치 {}건 — 경보 AL-6 을 남겼다",
        mismatches.len()
    );
    if strict {
        EXIT_MISMATCH
    } else {
        EXIT_OK
    }
}

// ─── 2. audit_cli.php ────────────────────────────────────────────────────────

fn audit_cli_allowed_results(action: &str) -> Option<&'static [&'static str]> {
    match action {
        "backup.run" => Some(&["allow", "error"]),
        "backup.restore" => Some(&["allow", "error"]),
        "audit.integrity" => Some(&["allow", "error"]),
        "alert.raised" => Some(&["allow"]),
        "file.purge" => Some(&["allow", "error"]),
        _ => None,
    }
}

fn audit_cli_usage(why: &str) -> i32 {
    eprintln!("[사용법 오류] {why}");
    eprintln!(
        "  php scripts/audit_cli.php <action> <allow|deny|error> [reason] [--target NAME] [--target-type file|user|system] [--level LEVEL] [--detail JSON]"
    );
    eprintln!(
        "  허용 action: backup.run, backup.restore, audit.integrity, alert.raised, file.purge"
    );
    EXIT_BAD_USAGE
}

fn json_depth_ok(v: &Value, depth: usize, max_depth: usize) -> bool {
    if depth >= max_depth {
        return false;
    }
    match v {
        Value::Array(arr) => arr.iter().all(|item| json_depth_ok(item, depth + 1, max_depth)),
        Value::Object(map) => map
            .values()
            .all(|val| json_depth_ok(val, depth + 1, max_depth)),
        _ => true,
    }
}

pub async fn cmd_audit_cli(args: &[String]) -> i32 {
    let mut positional: Vec<&str> = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        if a.starts_with("--") {
            if !a.contains('=') && args.get(i + 1).is_some_and(|next| !next.starts_with("--")) {
                i += 1;
            }
            i += 1;
            continue;
        }
        positional.push(a);
        i += 1;
    }

    let action = positional.first().copied().unwrap_or("");
    let result = positional.get(1).copied().unwrap_or("");
    let mut reason: Option<&str> = positional.get(2).copied();

    if action.is_empty() || result.is_empty() {
        return audit_cli_usage("action 과 result 는 필수다");
    }
    let Some(allowed_results) = audit_cli_allowed_results(action) else {
        return audit_cli_usage(&format!("배치가 남길 수 없는 action 이다: {action}"));
    };
    if !allowed_results.contains(&result) {
        return audit_cli_usage(&format!("{action} 에 허용되지 않는 result 다: {result}"));
    }

    if result == "allow" {
        if reason.is_some_and(|r| !r.is_empty()) {
            return audit_cli_usage("allow 에는 reason 을 붙이지 않는다 (ARCH 7.4 키는 action|allow 두 칸)");
        }
        reason = None;
    } else {
        let Some(r) = reason.filter(|r| !r.is_empty()) else {
            return audit_cli_usage(&format!("{result} 에는 reason 이 필요하다"));
        };
        if r.len() > 40 || !r.bytes().all(|b| b.is_ascii_lowercase() || b == b'_') {
            return audit_cli_usage(&format!(
                "reason 형태가 아니다 (소문자·밑줄 40자 이내): {r}"
            ));
        }
    }

    let target = option_val(args, "target");
    let target_type = option_val(args, "target-type").or(Some("system"));
    let level = option_val(args, "level");
    let detail_raw = option_val(args, "detail");
    let summary_override = option_val(args, "summary");
    let env_file = option_val(args, "env-file").map(Path::new);

    if let Some(tt) = target_type {
        if !matches!(tt, "file" | "user" | "system") {
            return audit_cli_usage(&format!("target-type 은 file/user/system 중 하나다: {tt}"));
        }
    }
    if let Some(lv) = level {
        if !matches!(lv, "public" | "internal" | "team" | "admin-only" | "private") {
            return audit_cli_usage(&format!(
                "level 은 public/internal/team/admin-only 중 하나다: {lv}"
            ));
        }
    }

    let detail = if let Some(raw) = detail_raw.filter(|s| !s.is_empty()) {
        if raw.len() > 8192 {
            return audit_cli_usage("detail JSON 이 8KB 를 넘는다");
        }
        let Ok(parsed) = serde_json::from_str::<Value>(raw) else {
            return audit_cli_usage("detail 이 JSON 객체가 아니다");
        };
        if (!parsed.is_object() && !parsed.is_array()) || !json_depth_ok(&parsed, 0, 6) {
            return audit_cli_usage("detail 이 JSON 객체가 아니다");
        }
        Some(parsed)
    } else {
        None
    };

    if let Err(msg) = render_summary(action, result, reason, target, level) {
        eprintln!(
            "[사용법 오류] {msg} — ARCHITECTURE 7.4 표와 src/Audit.php 에 먼저 추가한다"
        );
        return EXIT_BAD_USAGE;
    }

    let route = "cli:audit_cli.php";
    let (cfg, db) = match load_db_and_config(env_file).await {
        Ok(v) => v,
        Err(e) => {
            eprintln!("[실패] {route}: {e}");
            return EXIT_FAIL;
        }
    };

    let request_id = Uuid::new_v4();
    if let Err(e) = write_cli_audit(
        &db,
        &cfg,
        request_id,
        route,
        action,
        result,
        reason,
        target_type,
        None,
        target,
        level,
        detail,
        summary_override,
    )
    .await
    {
        if e.contains("요약 문장 틀이 없습니다") {
            eprintln!(
                "[사용법 오류] {e} — ARCHITECTURE 7.4 표와 src/Audit.php 에 먼저 추가한다"
            );
            return EXIT_BAD_USAGE;
        }
        eprintln!("[실패] {route}: {e}");
        return EXIT_FAIL;
    }

    let reason_suffix = reason.map(|r| format!(" {r}")).unwrap_or_default();
    println!("감사 기록: {action} {result}{reason_suffix}");
    EXIT_OK
}

// ─── 3. audit_chain.php (with pure-Rust RFC 1951/1952 gzip decompression) ───

#[derive(Clone)]
struct ChainEntry {
    date: String,
    hash: String,
    prev: String,
    lines: i64,
    bytes: i64,
}

#[derive(Clone)]
struct ChainStart {
    date: String,
    hash: String,
}

struct BitReader<'a> {
    data: &'a [u8],
    byte_pos: usize,
    bit_buf: u32,
    bit_cnt: u8,
}

impl<'a> BitReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            byte_pos: 0,
            bit_buf: 0,
            bit_cnt: 0,
        }
    }

    fn ensure(&mut self, n: u8) -> Result<(), String> {
        while self.bit_cnt < n {
            let b = *self
                .data
                .get(self.byte_pos)
                .ok_or_else(|| "gzip/deflate stream truncated".to_string())?;
            self.byte_pos += 1;
            self.bit_buf |= (b as u32) << self.bit_cnt;
            self.bit_cnt += 8;
        }
        Ok(())
    }

    fn read_bits(&mut self, n: u8) -> Result<u32, String> {
        if n == 0 {
            return Ok(0);
        }
        self.ensure(n)?;
        let val = self.bit_buf & ((1u32 << n) - 1);
        self.bit_buf >>= n;
        self.bit_cnt -= n;
        Ok(val)
    }

    fn align_byte(&mut self) {
        let discard = self.bit_cnt % 8;
        self.bit_buf >>= discard;
        self.bit_cnt -= discard;
    }

    fn bytes_consumed(&self) -> usize {
        self.byte_pos.saturating_sub((self.bit_cnt / 8) as usize)
    }

    fn read_aligned_bytes(&mut self, count: usize) -> Result<&'a [u8], String> {
        self.align_byte();
        let start = self.bytes_consumed();
        let end = start
            .checked_add(count)
            .ok_or_else(|| "deflate length overflow".to_string())?;
        let slice = self
            .data
            .get(start..end)
            .ok_or_else(|| "deflate stored block truncated".to_string())?;
        self.byte_pos = end;
        self.bit_buf = 0;
        self.bit_cnt = 0;
        Ok(slice)
    }
}

struct HuffTree {
    counts: [u16; 16],
    symbols: Vec<u16>,
}

impl HuffTree {
    fn from_lengths(lengths: &[u8]) -> Result<Self, String> {
        let mut counts = [0u16; 16];
        for &len in lengths {
            if len as usize > 15 {
                return Err("invalid huffman code length".to_string());
            }
            if len > 0 {
                counts[len as usize] += 1;
            }
        }
        let mut offs = [0u16; 16];
        let mut total: u16 = 0;
        for bits in 1..=15 {
            offs[bits] = total;
            total = total
                .checked_add(counts[bits])
                .ok_or_else(|| "huffman symbol overflow".to_string())?;
        }
        let mut symbols = vec![0u16; total as usize];
        for (sym, &len) in lengths.iter().enumerate() {
            if len > 0 {
                let idx = offs[len as usize] as usize;
                offs[len as usize] += 1;
                if let Some(slot) = symbols.get_mut(idx) {
                    *slot = sym as u16;
                }
            }
        }
        Ok(Self { counts, symbols })
    }

    fn decode(&self, reader: &mut BitReader<'_>) -> Result<u16, String> {
        let mut code: i32 = 0;
        let mut first: i32 = 0;
        let mut index: i32 = 0;
        for len in 1..=15 {
            code |= reader.read_bits(1)? as i32;
            let count = self.counts[len] as i32;
            if code - count < first {
                let pos = (index + (code - first)) as usize;
                return self
                    .symbols
                    .get(pos)
                    .copied()
                    .ok_or_else(|| "invalid huffman symbol".to_string());
            }
            index += count;
            first = (first + count) << 1;
            code <<= 1;
        }
        Err("invalid huffman code".to_string())
    }
}

fn inflate_deflate_stream(data: &[u8]) -> Result<(Vec<u8>, usize), String> {
    const LEN_BASE: [u16; 29] = [
        3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115,
        131, 163, 195, 227, 258,
    ];
    const LEN_EXTRA: [u8; 29] = [
        0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
    ];
    const DIST_BASE: [u16; 30] = [
        1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
        2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
    ];
    const DIST_EXTRA: [u8; 30] = [
        0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12,
        13, 13,
    ];
    const CL_ORDER: [usize; 19] = [
        16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 15, 1,
    ];

    let mut reader = BitReader::new(data);
    let mut out = Vec::new();

    loop {
        let bfinal = reader.read_bits(1)?;
        let btype = reader.read_bits(2)?;

        match btype {
            0 => {
                let hdr = reader.read_aligned_bytes(4)?;
                let len = u16::from_le_bytes([hdr[0], hdr[1]]);
                let nlen = u16::from_le_bytes([hdr[2], hdr[3]]);
                if len ^ nlen != 0xffff {
                    return Err("deflate stored block length mismatch".to_string());
                }
                let raw = reader.read_aligned_bytes(len as usize)?;
                out.extend_from_slice(raw);
            }
            1 | 2 => {
                let (lit_tree, dist_tree) = if btype == 1 {
                    let mut lit_lens = vec![0u8; 288];
                    for (idx, item) in lit_lens.iter_mut().enumerate() {
                        *item = match idx {
                            0..=143 => 8,
                            144..=255 => 9,
                            256..=279 => 7,
                            _ => 8,
                        };
                    }
                    let dist_lens = vec![5u8; 32];
                    (
                        HuffTree::from_lengths(&lit_lens)?,
                        HuffTree::from_lengths(&dist_lens)?,
                    )
                } else {
                    let hlit = reader.read_bits(5)? as usize + 257;
                    let hdist = reader.read_bits(5)? as usize + 1;
                    let hclen = reader.read_bits(4)? as usize + 4;
                    if hlit > 286 || hdist > 30 {
                        return Err("deflate header out of range".to_string());
                    }
                    let mut cl_lens = [0u8; 19];
                    for i in 0..hclen {
                        cl_lens[CL_ORDER[i]] = reader.read_bits(3)? as u8;
                    }
                    let cl_tree = HuffTree::from_lengths(&cl_lens)?;
                    let total = hlit + hdist;
                    let mut lens = Vec::with_capacity(total);
                    while lens.len() < total {
                        let sym = cl_tree.decode(&mut reader)?;
                        match sym {
                            0..=15 => lens.push(sym as u8),
                            16 => {
                                let prev = *lens
                                    .last()
                                    .ok_or_else(|| "deflate repeat with empty lengths".to_string())?;
                                let rep = reader.read_bits(2)? as usize + 3;
                                for _ in 0..rep {
                                    lens.push(prev);
                                }
                            }
                            17 => {
                                let rep = reader.read_bits(3)? as usize + 3;
                                lens.resize(lens.len() + rep, 0);
                            }
                            18 => {
                                let rep = reader.read_bits(7)? as usize + 11;
                                lens.resize(lens.len() + rep, 0);
                            }
                            _ => return Err("invalid code length symbol".to_string()),
                        }
                    }
                    if lens.len() != total {
                        return Err("deflate code length count mismatch".to_string());
                    }
                    (
                        HuffTree::from_lengths(&lens[..hlit])?,
                        HuffTree::from_lengths(&lens[hlit..])?,
                    )
                };

                loop {
                    let sym = lit_tree.decode(&mut reader)?;
                    if sym < 256 {
                        out.push(sym as u8);
                    } else if sym == 256 {
                        break;
                    } else {
                        let idx = (sym - 257) as usize;
                        if idx >= LEN_BASE.len() {
                            return Err("invalid deflate length symbol".to_string());
                        }
                        let len = LEN_BASE[idx] as usize
                            + reader.read_bits(LEN_EXTRA[idx])? as usize;
                        let d_sym = dist_tree.decode(&mut reader)? as usize;
                        if d_sym >= DIST_BASE.len() {
                            return Err("invalid deflate distance symbol".to_string());
                        }
                        let dist = DIST_BASE[d_sym] as usize
                            + reader.read_bits(DIST_EXTRA[d_sym])? as usize;
                        if dist == 0 || dist > out.len() {
                            return Err("deflate back-reference out of range".to_string());
                        }
                        for _ in 0..len {
                            let b = out[out.len() - dist];
                            out.push(b);
                        }
                    }
                }
            }
            _ => return Err("reserved deflate block type".to_string()),
        }

        if bfinal == 1 {
            reader.align_byte();
            return Ok((out, reader.bytes_consumed()));
        }
    }
}

fn decompress_gzip(gz_bytes: &[u8]) -> Result<Vec<u8>, String> {
    let mut pos = 0usize;
    let mut out = Vec::new();
    while pos < gz_bytes.len() {
        if pos + 10 > gz_bytes.len()
            || gz_bytes[pos] != 0x1f
            || gz_bytes[pos + 1] != 0x8b
            || gz_bytes[pos + 2] != 0x08
        {
            return Err("invalid gzip header".to_string());
        }
        let flg = gz_bytes[pos + 3];
        pos += 10;
        if flg & 0x04 != 0 {
            if pos + 2 > gz_bytes.len() {
                return Err("truncated gzip extra".to_string());
            }
            let xlen = u16::from_le_bytes([gz_bytes[pos], gz_bytes[pos + 1]]) as usize;
            pos += 2 + xlen;
        }
        if flg & 0x08 != 0 {
            while pos < gz_bytes.len() && gz_bytes[pos] != 0 {
                pos += 1;
            }
            pos += 1;
        }
        if flg & 0x10 != 0 {
            while pos < gz_bytes.len() && gz_bytes[pos] != 0 {
                pos += 1;
            }
            pos += 1;
        }
        if flg & 0x02 != 0 {
            pos += 2;
        }
        if pos > gz_bytes.len() {
            return Err("truncated gzip header fields".to_string());
        }
        let (member, consumed) = inflate_deflate_stream(&gz_bytes[pos..])?;
        out.extend_from_slice(&member);
        pos += consumed;
        if pos + 8 > gz_bytes.len() {
            return Err("truncated gzip trailer".to_string());
        }
        pos += 8;
    }
    Ok(out)
}

fn resolve_chain_file() -> Result<PathBuf, i32> {
    if let Ok(ov) = std::env::var("TBOX_AUDIT_CHAIN_FILE") {
        if !ov.is_empty() {
            let valid = ov.starts_with('/')
                && ov.ends_with(".txt")
                && !ov.contains("..")
                && ov.len() > 5
                && ov.bytes().all(|b| {
                    b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'/' | b'-')
                });
            if !valid {
                eprintln!("[설정 오류] TBOX_AUDIT_CHAIN_FILE 은 .txt 로 끝나는 절대 경로");
                return Err(EXIT_BAD_USAGE);
            }
            return Ok(PathBuf::from(ov));
        }
    }
    Ok(PathBuf::from(CHAIN_DEFAULT_FILE))
}

fn chain_valid_date(date: &str) -> bool {
    let b = date.as_bytes();
    if b.len() != 10
        || b[4] != b'-'
        || b[7] != b'-'
        || !b[..4].iter().all(u8::is_ascii_digit)
        || !b[5..7].iter().all(u8::is_ascii_digit)
        || !b[8..10].iter().all(u8::is_ascii_digit)
    {
        return false;
    }
    NaiveDate::parse_from_str(date, "%Y-%m-%d").is_ok()
}

fn chain_is_placeholder(entry: &ChainEntry) -> bool {
    entry.lines == 0
        && entry.bytes == 0
        && constant_time_eq(CHAIN_EMPTY_FILE_HASH, &entry.hash)
}

fn chain_hash_of(path: &Path) -> Result<(String, i64, i64), String> {
    let raw_bytes = fs::read(path)
        .map_err(|e| format!("감사 로그 파일을 열 수 없습니다({}): {e}", path.display()))?;
    let content = if path.to_string_lossy().ends_with(".gz") {
        decompress_gzip(&raw_bytes)
            .map_err(|e| format!("감사 로그 압축 해제 실패({}): {e}", path.display()))?
    } else {
        raw_bytes
    };

    let mark = CHAIN_SELF_MARK.as_bytes();
    let mut hasher = Sha256::new();
    let mut lines: i64 = 0;
    let mut bytes: i64 = 0;

    for line in content.split_inclusive(|&b| b == b'\n') {
        if line.windows(mark.len()).any(|w| w == mark) {
            continue;
        }
        hasher.update(line);
        lines += 1;
        bytes += line.len() as i64;
    }

    Ok((hex::encode(hasher.finalize()), lines, bytes))
}

fn chain_file_for(live: &Path, date: &str, today: &str) -> Option<PathBuf> {
    if date == today {
        return if live.is_file() {
            Some(live.to_path_buf())
        } else {
            None
        };
    }
    let stamp = date.replace('-', "");
    let next_stamp = NaiveDate::parse_from_str(date, "%Y-%m-%d")
        .ok()
        .and_then(|d| d.succ_opt())
        .map(|d| d.format("%Y%m%d").to_string())
        .unwrap_or_default();
    let live_str = live.to_string_lossy();
    for suffix in [stamp, next_stamp] {
        if suffix.is_empty() {
            continue;
        }
        for ext in ["", ".gz"] {
            let candidate = PathBuf::from(format!("{live_str}-{suffix}{ext}"));
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

fn is_hex_64(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn chain_read(chain_file: &Path) -> Result<Vec<ChainEntry>, String> {
    if !chain_file.is_file() {
        return Ok(Vec::new());
    }
    let raw = fs::read_to_string(chain_file)
        .map_err(|e| format!("체인 파일을 읽을 수 없습니다({}): {e}", chain_file.display()))?;
    let mut out = Vec::new();
    for (n, line) in raw.lines().enumerate() {
        if line.is_empty() || line.starts_with('#') || line.starts_with("start ") {
            continue;
        }
        let p: Vec<&str> = line.trim().split_whitespace().collect();
        if p.len() < 3 {
            return Err(format!(
                "체인 파일 {}번째 줄의 형식이 잘못되었습니다",
                n + 1
            ));
        }
        let lines = p.get(3).and_then(|s| s.parse::<i64>().ok()).unwrap_or(-1);
        let bytes = p.get(4).and_then(|s| s.parse::<i64>().ok()).unwrap_or(-1);
        out.push(ChainEntry {
            date: p[0].to_string(),
            hash: p[1].to_string(),
            prev: p[2].to_string(),
            lines,
            bytes,
        });
    }
    Ok(out)
}

fn chain_read_start(chain_file: &Path) -> Result<Option<ChainStart>, String> {
    if !chain_file.is_file() {
        return Ok(None);
    }
    let raw = fs::read_to_string(chain_file)
        .map_err(|e| format!("체인 파일을 읽을 수 없습니다({}): {e}", chain_file.display()))?;
    let mut start: Option<ChainStart> = None;
    for line in raw.lines() {
        if !line.starts_with("start ") {
            continue;
        }
        let p: Vec<&str> = line.trim().split_whitespace().collect();
        if start.is_some() || p.len() != 3 || !chain_valid_date(p[1]) || !is_hex_64(p[2]) {
            return Err("체인 파일의 검증 시작점 줄이 올바르지 않습니다".to_string());
        }
        start = Some(ChainStart {
            date: p[1].to_string(),
            hash: p[2].to_string(),
        });
    }
    Ok(start)
}

fn chain_first_prev(start: Option<&ChainStart>) -> String {
    match start {
        Some(s) => s.hash.clone(),
        None => CHAIN_GENESIS.to_string(),
    }
}

fn chain_write(
    chain_file: &Path,
    chain: &[ChainEntry],
    start_override: Option<Option<&ChainStart>>,
) -> Result<(), String> {
    let existing_start;
    let start_ref = match start_override {
        Some(s) => s,
        None => {
            existing_start = chain_read_start(chain_file)?;
            existing_start.as_ref()
        }
    };
    let mut body = String::from(
        "# t-box 감사 로그 해시 체인 (scripts/audit_chain.php, ARCH 7.1 · R-11)\n\
         # 날짜 sha256 직전해시 줄수 바이트수 · start 줄 = 검증 시작점(3년 지난 날을 접은 자리)\n",
    );
    if let Some(s) = start_ref {
        body.push_str(&format!("start {} {}\n", s.date, s.hash));
    }
    for e in chain {
        body.push_str(&format!(
            "{} {} {} {} {}\n",
            e.date, e.hash, e.prev, e.lines, e.bytes
        ));
    }
    cli_write_private(chain_file, &body)
}

fn prefix12(s: &str) -> &str {
    let end = s.char_indices().nth(12).map(|(i, _)| i).unwrap_or(s.len());
    &s[..end]
}

pub async fn cmd_audit_chain(args: &[String]) -> i32 {
    let chain_file = match resolve_chain_file() {
        Ok(p) => p,
        Err(code) => return code,
    };
    let env_file = option_val(args, "env-file").map(Path::new);
    let route = "cli:audit_chain.php";
    let request_id = Uuid::new_v4();

    let (cfg, db) = match load_db_and_config(env_file).await {
        Ok(v) => v,
        Err(e) => {
            eprintln!("[실패] {route}: {e}");
            return EXIT_FAIL;
        }
    };

    let today_date = Utc::now().with_timezone(&kst_offset()).date_naive();
    let today = today_date.format("%Y-%m-%d").to_string();

    if has_flag(args, "verify") {
        let chain = match chain_read(&chain_file) {
            Ok(c) => c,
            Err(e) => {
                eprintln!("[실패] {route}: {e}");
                return EXIT_FAIL;
            }
        };
        if chain.is_empty() {
            println!("체인 파일이 비어 있다 — 검산할 것이 없다.");
            return EXIT_OK;
        }
        let start = match chain_read_start(&chain_file) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("[실패] {route}: {e}");
                return EXIT_FAIL;
            }
        };
        let mut prev = chain_first_prev(start.as_ref());
        let mut open = false;
        let mut bad: Vec<Value> = Vec::new();

        if let Some(ref s) = start {
            println!(
                "  검증 시작점 {} ({}…) — 그 앞은 3년이 지나 접었다",
                s.date,
                prefix12(&s.hash)
            );
        }

        for e in &chain {
            if !constant_time_eq(&prev, &e.prev) {
                bad.push(json!({ "date": e.date, "kind": "prev_broken" }));
            }
            if e.date == today {
                open = true;
                println!(
                    "  {}  … 열린 날 — 검산 제외 (기록 {}…, {}줄)",
                    e.date,
                    prefix12(&e.hash),
                    e.lines
                );
                prev = e.hash.clone();
                continue;
            }
            match chain_file_for(&cfg.audit_log_file, &e.date, &today) {
                None => {
                    println!(
                        "  {}  파일 없음(회전·보존기간 경과) — 연결만 확인",
                        e.date
                    );
                }
                Some(path) => {
                    let (h, lines, bytes) = match chain_hash_of(&path) {
                        Ok(v) => v,
                        Err(err) => {
                            eprintln!("[실패] {route}: {err}");
                            return EXIT_FAIL;
                        }
                    };
                    if !constant_time_eq(&e.hash, &h) {
                        bad.push(json!({ "date": e.date, "kind": "hash_changed" }));
                        eprintln!(
                            "  {}  ✖ 해시 불일치 (기록 {}… / 지금 {}…)",
                            e.date,
                            prefix12(&e.hash),
                            prefix12(&h)
                        );
                    } else if e.lines >= 0 && (e.lines != lines || e.bytes != bytes) {
                        bad.push(json!({ "date": e.date, "kind": "count_changed" }));
                        eprintln!("  {}  ✖ 줄 수·바이트 수 불일치", e.date);
                    } else {
                        println!("  {}  ✔ {}줄 {}바이트", e.date, lines, bytes);
                    }
                }
            }
            prev = e.hash.clone();
        }

        let checked = chain.len().saturating_sub(usize::from(open));
        if bad.is_empty() {
            if let Err(e) = write_cli_audit(
                &db,
                &cfg,
                request_id,
                route,
                "audit.integrity",
                "allow",
                None,
                Some("system"),
                None,
                Some("audit_chain_verify"),
                None,
                Some(json!({ "checked": checked, "mismatches": 0 })),
                None,
            )
            .await
            {
                eprintln!("[실패] {route}: {e}");
                return EXIT_FAIL;
            }
            let open_msg = if open {
                ", 오늘은 열린 날이라 검산 제외"
            } else {
                ""
            };
            let start_msg = start
                .as_ref()
                .map(|s| format!(", 시작점 {} 부터", s.date))
                .unwrap_or_default();
            println!(
                "결과: 통과 ({checked}일치 연결·해시 일치{open_msg}{start_msg})"
            );
            return EXIT_OK;
        }

        if let Err(e) = write_cli_audit(
            &db,
            &cfg,
            request_id,
            route,
            "audit.integrity",
            "error",
            Some("mismatch"),
            Some("system"),
            None,
            Some("audit_chain_verify"),
            None,
            Some(json!({ "checked": checked, "mismatches": bad })),
            None,
        )
        .await
        {
            eprintln!("[실패] {route}: {e}");
            return EXIT_FAIL;
        }

        let evidence = json!({
            "rule_text": "감사 로그 해시 체인 검산 실패 — 닫힌 날의 연결·해시가 어긋남",
            "source": "audit_chain_verify",
            "broken": bad,
        });
        if let Err(e) = raise_alert_al6(&db, &cfg, env_file, request_id, route, evidence).await {
            eprintln!("[실패] {route}: {e}");
            return EXIT_FAIL;
        }
        eprintln!(
            "결과: 실패 — 어긋난 날 {}개. 경보 AL-6 을 남겼다",
            bad.len()
        );
        return EXIT_MISMATCH;
    }

    if let Some(reseal) = option_val(args, "reseal") {
        if !chain_valid_date(reseal) {
            eprintln!("[사용법 오류] --reseal 은 YYYY-MM-DD 형식이다");
            return EXIT_BAD_USAGE;
        }
        if reseal >= today.as_str() {
            eprintln!(
                "[사용법 오류] --reseal 은 닫힌 날(어제 이전)에만 쓴다: {reseal}"
            );
            return EXIT_BAD_USAGE;
        }
        let mut chain = match chain_read(&chain_file) {
            Ok(c) => c,
            Err(e) => {
                eprintln!("[실패] {route}: {e}");
                return EXIT_FAIL;
            }
        };
        let Some(at) = chain.iter().position(|e| e.date == reseal) else {
            eprintln!(
                "[사용법 오류] 체인에 {reseal} 항목이 없다 — 재봉인할 것이 없다"
            );
            return EXIT_BAD_USAGE;
        };
        let Some(path) = chain_file_for(&cfg.audit_log_file, reseal, &today) else {
            eprintln!(
                "[실패] {reseal} 의 감사 로그 파일을 찾을 수 없다 — 재봉인하지 않는다"
            );
            return EXIT_FAIL;
        };
        let (hash, lines, bytes) = match chain_hash_of(&path) {
            Ok(v) => v,
            Err(e) => {
                eprintln!("[실패] {route}: {e}");
                return EXIT_FAIL;
            }
        };
        let old = chain[at].clone();
        if constant_time_eq(&old.hash, &hash) && old.lines == lines && old.bytes == bytes {
            println!(
                "{} 는 이미 지금 파일과 같은 값이다 ({}…, {}줄) — 바꾸지 않는다.",
                reseal,
                prefix12(&hash),
                lines
            );
            return EXIT_OK;
        }

        chain[at] = ChainEntry {
            date: reseal.to_string(),
            hash: hash.clone(),
            prev: old.prev.clone(),
            lines,
            bytes,
        };
        let mut relinked = 0usize;
        let mut prev = hash.clone();
        for item in chain.iter_mut().skip(at + 1) {
            if !constant_time_eq(&item.prev, &prev) {
                item.prev = prev.clone();
                relinked += 1;
            }
            prev = item.hash.clone();
        }

        if let Err(e) = write_cli_audit(
            &db,
            &cfg,
            request_id,
            route,
            "audit.integrity",
            "allow",
            None,
            Some("system"),
            None,
            Some("audit_chain_reseal"),
            None,
            Some(json!({
                "checked": lines,
                "mismatches": 0,
                "log_date": reseal,
                "chain_prev": old.prev,
                "chain_hash": hash,
                "bytes": bytes,
                "resealed_from_hash": old.hash,
                "resealed_from_lines": old.lines,
                "resealed_from_bytes": old.bytes,
                "relinked": relinked,
            })),
            None,
        )
        .await
        {
            eprintln!("[실패] {route}: {e}");
            return EXIT_FAIL;
        }

        if let Err(e) = chain_write(&chain_file, &chain, None) {
            eprintln!("[실패] {route}: {e}");
            return EXIT_FAIL;
        }

        println!(
            "{} 재봉인: {}… → {}… ({}줄 {}바이트, 뒤따르는 {}개 항목 재연결)",
            reseal,
            prefix12(&old.hash),
            prefix12(&hash),
            lines,
            bytes,
            relinked
        );
        return EXIT_OK;
    }

    let date_opt = option_val(args, "date");
    if date_opt.is_some() && has_flag(args, "yesterday") {
        eprintln!("[사용법 오류] --date 와 --yesterday 를 함께 쓸 수 없다");
        return EXIT_BAD_USAGE;
    }
    let yesterday = (today_date - Duration::days(1))
        .format("%Y-%m-%d")
        .to_string();
    let date = date_opt.unwrap_or(&yesterday);

    if !chain_valid_date(date) {
        eprintln!("[사용법 오류] --date 는 YYYY-MM-DD 형식이다");
        return EXIT_BAD_USAGE;
    }
    if date >= today.as_str() {
        eprintln!("[사용법 오류] 오늘(열린 날)과 미래 날짜는 봉인하지 않는다 — 어제 이전만");
        return EXIT_BAD_USAGE;
    }

    if date_opt.is_none() {
        let trim_date = NaiveDate::from_ymd_opt(
            today_date.year() - 3,
            today_date.month(),
            today_date.day(),
        )
        .unwrap_or_else(|| NaiveDate::from_ymd_opt(today_date.year() - 3, 2, 28).expect("valid"));
        let trim_before = trim_date.format("%Y-%m-%d").to_string();
        let chain_now = match chain_read(&chain_file) {
            Ok(c) => c,
            Err(e) => {
                eprintln!("[실패] {route}: {e}");
                return EXIT_FAIL;
            }
        };
        let mut keep = Vec::new();
        let mut folded = Vec::new();
        for e in chain_now {
            if e.date < trim_before {
                folded.push(e);
            } else {
                keep.push(e);
            }
        }
        if let Some(last) = folded.last() {
            let new_start = ChainStart {
                date: last.date.clone(),
                hash: last.hash.clone(),
            };
            if let Err(e) = write_cli_audit(
                &db,
                &cfg,
                request_id,
                route,
                "audit.chain_trim",
                "allow",
                None,
                Some("system"),
                None,
                Some("audit_chain_trim"),
                None,
                Some(json!({
                    "checked": folded.len(),
                    "log_date": new_start.date,
                    "chain_hash": new_start.hash,
                    "mismatches": 0,
                })),
                None,
            )
            .await
            {
                eprintln!("[실패] {route}: {e}");
                return EXIT_FAIL;
            }
            if let Err(e) = chain_write(&chain_file, &keep, Some(Some(&new_start))) {
                eprintln!("[실패] {route}: {e}");
                return EXIT_FAIL;
            }
            println!(
                "3년 지난 날 {}개를 접었다 — 검증 시작점 {} ({}…)",
                folded.len(),
                new_start.date,
                prefix12(&new_start.hash)
            );
        }
    }

    let chain_start = match chain_read_start(&chain_file) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("[실패] {route}: {e}");
            return EXIT_FAIL;
        }
    };
    if let Some(ref cs) = chain_start {
        if date <= cs.date.as_str() {
            eprintln!(
                "[사용법 오류] {} 는 검증 시작점({}) 앞이라 봉인하지 않는다 — 3년 지난 날은 접혀 있다",
                date, cs.date
            );
            return EXIT_BAD_USAGE;
        }
    }

    let Some(path) = chain_file_for(&cfg.audit_log_file, date, &today) else {
        println!("{date} 의 감사 로그 파일이 없다 — 체인에 적지 않는다.");
        return EXIT_OK;
    };

    let (hash, lines, bytes) = match chain_hash_of(&path) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("[실패] {route}: {e}");
            return EXIT_FAIL;
        }
    };

    let mut chain = match chain_read(&chain_file) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("[실패] {route}: {e}");
            return EXIT_FAIL;
        }
    };

    let found = chain.iter().position(|e| e.date == date);
    let mut placeholder_from: Option<ChainEntry> = None;
    let mut relinked: usize = 0;

    let prev_for_log = if let Some(idx) = found {
        let old = chain[idx].clone();
        if old.hash == hash {
            println!(
                "{} 이미 같은 값으로 기록돼 있다 ({}…, {}줄) — 바꾸지 않는다.",
                date,
                prefix12(&hash),
                lines
            );
        } else if chain_is_placeholder(&old) {
            placeholder_from = Some(old.clone());
            chain[idx] = ChainEntry {
                date: date.to_string(),
                hash: hash.clone(),
                prev: old.prev.clone(),
                lines,
                bytes,
            };
            if let Some(next_entry) = chain.get_mut(idx + 1) {
                if constant_time_eq(&next_entry.prev, &old.hash) {
                    next_entry.prev = hash.clone();
                    relinked += 1;
                }
            }
            if let Err(e) = chain_write(&chain_file, &chain, None) {
                eprintln!("[실패] {route}: {e}");
                return EXIT_FAIL;
            }
            println!(
                "{} 봉인 (빈 자리표시를 갈아 끼웠다): {}… → {}… {}줄 {}바이트, 뒤 연결 {}개 재연결",
                date,
                prefix12(&old.hash),
                prefix12(&hash),
                lines,
                bytes,
                relinked
            );
        } else {
            if let Err(e) = write_cli_audit(
                &db,
                &cfg,
                request_id,
                route,
                "audit.integrity",
                "error",
                Some("mismatch"),
                Some("system"),
                None,
                Some("audit_chain"),
                None,
                Some(json!({
                    "checked": 1,
                    "mismatches": [{ "date": date, "kind": "closed_day_changed" }],
                    "chain_prev": old.hash,
                    "chain_hash": hash,
                })),
                None,
            )
            .await
            {
                eprintln!("[실패] {route}: {e}");
                return EXIT_FAIL;
            }
            let evidence = json!({
                "rule_text": "이미 닫힌 날의 감사 로그 해시가 달라짐 — 변조 의심",
                "source": "audit_chain",
                "date": date,
                "kind": "closed_day_changed",
            });
            if let Err(e) =
                raise_alert_al6(&db, &cfg, env_file, request_id, route, evidence).await
            {
                eprintln!("[실패] {route}: {e}");
                return EXIT_FAIL;
            }
            eprintln!(
                "{date} 는 이미 닫힌 날인데 해시가 달라졌다 — 경보 AL-6. 체인은 고치지 않는다."
            );
            return EXIT_MISMATCH;
        }
        old.prev
    } else {
        let mut prev = chain_first_prev(chain_start.as_ref());
        for e in &chain {
            if e.date.as_str() < date {
                prev = e.hash.clone();
            }
        }
        chain.push(ChainEntry {
            date: date.to_string(),
            hash: hash.clone(),
            prev: prev.clone(),
            lines,
            bytes,
        });
        chain.sort_by(|a, b| a.date.cmp(&b.date));
        if let Err(e) = chain_write(&chain_file, &chain, None) {
            eprintln!("[실패] {route}: {e}");
            return EXIT_FAIL;
        }
        println!(
            "{} 기록: {}… (직전 {}…) {}줄 {}바이트",
            date,
            prefix12(&hash),
            prefix12(&prev),
            lines,
            bytes
        );
        prev
    };

    let mut detail = Map::new();
    detail.insert("checked".to_string(), json!(lines));
    detail.insert("mismatches".to_string(), json!(0));
    detail.insert("chain_prev".to_string(), json!(prev_for_log));
    detail.insert("chain_hash".to_string(), json!(hash));
    detail.insert("log_date".to_string(), json!(date));
    detail.insert("bytes".to_string(), json!(bytes));

    if let Some(pf) = placeholder_from {
        detail.insert("resealed_from_hash".to_string(), json!(pf.hash));
        detail.insert("resealed_from_lines".to_string(), json!(pf.lines));
        detail.insert("resealed_from_bytes".to_string(), json!(pf.bytes));
        detail.insert("placeholder".to_string(), json!(true));
        detail.insert("relinked".to_string(), json!(relinked));
    }

    if let Err(e) = write_cli_audit(
        &db,
        &cfg,
        request_id,
        route,
        "audit.integrity",
        "allow",
        None,
        Some("system"),
        None,
        Some("audit_chain"),
        None,
        Some(Value::Object(detail)),
        None,
    )
    .await
    {
        eprintln!("[실패] {route}: {e}");
        return EXIT_FAIL;
    }

    EXIT_OK
}

// ─── 4. whiteboard_chain.php ─────────────────────────────────────────────────

#[derive(FromRow)]
struct WhiteboardRecord {
    id: i64,
    public_id: String,
    state: String,
    last_seq: i64,
}

#[derive(FromRow)]
struct WhiteboardEventRecord {
    seq: i64,
    element_id: String,
    op: String,
    actor_id: i64,
    element_version: i32,
    data: Value,
    prev_hash: String,
    hash: String,
    at_utc: String,
}

#[derive(FromRow)]
struct WhiteboardSnapshotRecord {
    scene: Value,
    scene_sha256: String,
    last_seq: i64,
    chain_head: String,
}

fn canonical_json_wb(val: &Value) -> String {
    use std::fmt::Write as _;
    fn write_val(v: &Value, out: &mut String) {
        match v {
            Value::Null => out.push_str("null"),
            Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
            Value::Number(n) => {
                if let Some(i) = n.as_i64() {
                    let _ = write!(out, "{i}");
                } else if let Some(u) = n.as_u64() {
                    let _ = write!(out, "{u}");
                } else if let Some(f) = n.as_f64() {
                    if f == 0.0 {
                        out.push('0');
                    } else if let Ok(s) = serde_json::to_string(n) {
                        out.push_str(&s);
                    } else {
                        out.push_str("null");
                    }
                }
            }
            Value::String(s) => {
                if let Ok(escaped) = serde_json::to_string(s) {
                    out.push_str(&escaped);
                }
            }
            Value::Array(arr) => {
                out.push('[');
                for (idx, item) in arr.iter().enumerate() {
                    if idx > 0 {
                        out.push(',');
                    }
                    write_val(item, out);
                }
                out.push(']');
            }
            Value::Object(map) => {
                let mut entries: Vec<(&String, &Value)> = map.iter().collect();
                entries.sort_by(|a, b| a.0.cmp(b.0));
                out.push('{');
                for (idx, (k, val_item)) in entries.iter().enumerate() {
                    if idx > 0 {
                        out.push(',');
                    }
                    if let Ok(ek) = serde_json::to_string(k) {
                        out.push_str(&ek);
                    }
                    out.push(':');
                    write_val(val_item, out);
                }
                out.push('}');
            }
        }
    }
    let mut out = String::new();
    write_val(val, &mut out);
    out
}

fn wb_event_hash(ev: &WhiteboardEventRecord) -> String {
    let data_sha256 = sha256_hex(canonical_json_wb(&ev.data).as_bytes());
    let payload = json!({
        "prev": ev.prev_hash,
        "seq": ev.seq,
        "element": ev.element_id,
        "op": ev.op,
        "actor": ev.actor_id,
        "at": ev.at_utc,
        "version": ev.element_version,
        "data_sha256": data_sha256,
    });
    sha256_hex(canonical_json_wb(&payload).as_bytes())
}

fn is_lower_uuid_str(s: &str) -> bool {
    s.len() == 36
        && s.bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f' | b'-'))
        && Uuid::parse_str(s).is_ok()
}

pub async fn cmd_whiteboard_chain(args: &[String]) -> i32 {
    let mut only: Option<String> = None;
    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        match arg {
            "--verify" | "--strict" => {
                i += 1;
            }
            "--whiteboard" => {
                let Some(v) = args.get(i + 1) else {
                    eprintln!("Usage: whiteboard_chain.php --verify [--whiteboard UUID] [--strict]");
                    return EXIT_BAD_USAGE;
                };
                if !is_lower_uuid_str(v) {
                    eprintln!("Usage: whiteboard_chain.php --verify [--whiteboard UUID] [--strict]");
                    return EXIT_BAD_USAGE;
                }
                only = Some(v.clone());
                i += 2;
            }
            "--env-file" => {
                if args.get(i + 1).is_none() {
                    eprintln!("Usage: whiteboard_chain.php --verify [--whiteboard UUID] [--strict]");
                    return EXIT_BAD_USAGE;
                }
                i += 2;
            }
            _ if arg.starts_with("--whiteboard=") => {
                let v = &arg["--whiteboard=".len()..];
                if !is_lower_uuid_str(v) {
                    eprintln!("Usage: whiteboard_chain.php --verify [--whiteboard UUID] [--strict]");
                    return EXIT_BAD_USAGE;
                }
                only = Some(v.to_string());
                i += 1;
            }
            _ if arg.starts_with("--env-file=") => {
                i += 1;
            }
            _ => {
                eprintln!("Usage: whiteboard_chain.php --verify [--whiteboard UUID] [--strict]");
                return EXIT_BAD_USAGE;
            }
        }
    }

    let env_file = option_val(args, "env-file").map(Path::new);
    let route = "cli:whiteboard_chain.php";
    let request_id = Uuid::new_v4();

    let (cfg, db) = match load_db_and_config(env_file).await {
        Ok(v) => v,
        Err(e) => {
            eprintln!("[실패] {route}: {e}");
            return EXIT_FAIL;
        }
    };

    let boards: Vec<WhiteboardRecord> = if let Some(uuid_str) = &only {
        match sqlx::query_as::<_, WhiteboardRecord>(
            "SELECT id, public_id::text AS public_id, state, last_seq \
               FROM community.whiteboards \
              WHERE public_id = CAST($1 AS uuid)",
        )
        .bind(uuid_str)
        .fetch_all(db.pool())
        .await
        {
            Ok(b) => b,
            Err(e) => {
                eprintln!("[실패] {route}: whiteboards 조회 실패: {e}");
                return EXIT_FAIL;
            }
        }
    } else {
        match sqlx::query_as::<_, WhiteboardRecord>(
            "SELECT id, public_id::text AS public_id, state, last_seq \
               FROM community.whiteboards",
        )
        .fetch_all(db.pool())
        .await
        {
            Ok(b) => b,
            Err(e) => {
                eprintln!("[실패] {route}: whiteboards 조회 실패: {e}");
                return EXIT_FAIL;
            }
        }
    };

    let mut errors: Vec<String> = Vec::new();
    let mut checked: usize = 0;

    for board in &boards {
        let mut prior = WHITEBOARD_ZERO_HASH.to_string();
        let mut seq: i64 = 0;
        let mut tips: HashMap<i64, String> = HashMap::new();
        tips.insert(0, prior.clone());

        let events = match sqlx::query_as::<_, WhiteboardEventRecord>(
            "SELECT seq, element_id, op, actor_id, element_version, data, prev_hash, hash, \
                    to_char(at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS at_utc \
               FROM community.whiteboard_events \
              WHERE whiteboard_id = $1 \
              ORDER BY seq",
        )
        .bind(board.id)
        .fetch_all(db.pool())
        .await
        {
            Ok(ev) => ev,
            Err(e) => {
                eprintln!("[실패] {route}: whiteboard_events 조회 실패: {e}");
                return EXIT_FAIL;
            }
        };

        for ev in &events {
            checked += 1;
            seq += 1;
            let expected_hash = wb_event_hash(ev);
            if ev.seq != seq
                || !constant_time_eq(&prior, &ev.prev_hash)
                || !constant_time_eq(&ev.hash, &expected_hash)
            {
                errors.push(format!("{}:{}", board.public_id, ev.seq));
            }
            prior = ev.hash.clone();
            tips.insert(ev.seq, prior.clone());
        }

        if seq != board.last_seq {
            errors.push(format!("{}:last_seq", board.public_id));
        }

        let snapshot = match sqlx::query_as::<_, WhiteboardSnapshotRecord>(
            "SELECT scene, scene_sha256, last_seq, chain_head \
               FROM community.whiteboard_snapshots \
              WHERE whiteboard_id = $1",
        )
        .bind(board.id)
        .fetch_optional(db.pool())
        .await
        {
            Ok(s) => s,
            Err(e) => {
                eprintln!("[실패] {route}: whiteboard_snapshots 조회 실패: {e}");
                return EXIT_FAIL;
            }
        };

        if let Some(snap) = snapshot {
            let actual = sha256_hex(canonical_json_wb(&snap.scene).as_bytes());
            let tip_ok = tips
                .get(&snap.last_seq)
                .is_some_and(|t| constant_time_eq(t, &snap.chain_head));
            if !constant_time_eq(&actual, &snap.scene_sha256) || !tip_ok {
                errors.push(format!("{}:snapshot", board.public_id));
            }
        } else if board.state == "locked" {
            errors.push(format!("{}:missing_snapshot", board.public_id));
        }
    }

    println!(
        "{}",
        json!({
            "boards": boards.len(),
            "events": checked,
            "mismatches": errors.len(),
        })
    );

    if !errors.is_empty() {
        let sample: Vec<&str> = errors.iter().take(50).map(String::as_str).collect();
        let evidence = json!({
            "source": "whiteboard_chain",
            "mismatches": sample,
        });
        if let Err(e) = raise_alert_al6(&db, &cfg, env_file, request_id, route, evidence).await {
            eprintln!("[실패] {route}: {e}");
            return EXIT_FAIL;
        }
        return EXIT_MISMATCH;
    }

    EXIT_OK
}

// ─── 5. wiki_check.php (no .env / no DB) ─────────────────────────────────────

const WIKI_BOOKS: &[&str] = &["qaredi", "tbox", "community"];
const WIKI_BLOCK_TYPES: &[&str] = &[
    "p",
    "list",
    "steps",
    "table",
    "code",
    "callout",
    "terms",
    "refs",
    "link",
    "checklist",
];
const WIKI_CALLOUT_KINDS: &[&str] = &["why", "how", "check", "risk", "try", "term"];
const WIKI_REF_DOCS: &[&str] = &[
    "PRD",
    "ARCH",
    "SECURITY",
    "STAGES",
    "README",
    "CLAUDE",
    "DIRECTIVE",
    "PLAN",
];
const WIKI_CHECK_MARKS: &[&str] = &["ok", "open", "todo", "na"];
const WIKI_INDEX_LIST_KEYS: &[&str] = &[
    "pages", "entries", "items", "articles", "list", "docs", "guide", "guides", "stage", "stages",
];

fn detect_repo_root(explicit: Option<&str>, marker: &str) -> PathBuf {
    if let Some(r) = explicit {
        let trimmed = r.trim_end_matches(['/', '\\']);
        return if trimmed.is_empty() {
            PathBuf::from("/")
        } else {
            PathBuf::from(trimmed)
        };
    }
    let cwd_cand = PathBuf::from(".");
    if cwd_cand.join(marker).exists() {
        return cwd_cand;
    }
    let parent_cand = PathBuf::from("..");
    if parent_cand.join(marker).exists() {
        return parent_cand;
    }
    cwd_cand
}

fn wiki_is_valid_slug(slug: &str) -> bool {
    !slug.is_empty()
        && slug.len() <= 40
        && (slug.as_bytes()[0].is_ascii_lowercase() || slug.as_bytes()[0].is_ascii_digit())
        && slug
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn wiki_is_valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 40
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn wiki_is_valid_date(d: &str) -> bool {
    let b = d.as_bytes();
    b.len() == 10
        && b[4] == b'-'
        && b[7] == b'-'
        && b[..4].iter().all(u8::is_ascii_digit)
        && b[5..7].iter().all(u8::is_ascii_digit)
        && b[8..10].iter().all(u8::is_ascii_digit)
}

fn wiki_is_book(book: &str) -> bool {
    WIKI_BOOKS.contains(&book)
}

fn wiki_valid_stage(book: &str, stage: Option<&Value>) -> bool {
    let Some(val) = stage else {
        return false;
    };
    match book {
        "tbox" => val.as_i64().is_some_and(|n| (1..=28).contains(&n)),
        "community" => val.as_str().is_some_and(|s| {
            let b = s.as_bytes();
            let digits = b.iter().take_while(|c| c.is_ascii_digit()).count();
            if !(1..=2).contains(&digits) {
                return false;
            }
            let rest = &b[digits..];
            rest.is_empty()
                || rest == b"+"
                || (rest.len() == 2 && rest[0] == b'-' && rest[1].is_ascii_uppercase())
        }),
        "qaredi" => val.as_str().is_some_and(|s| {
            let Some(tail) = s.strip_prefix("Q-") else {
                return false;
            };
            (1..=2).contains(&tail.len()) && tail.bytes().all(|c| c.is_ascii_digit())
        }),
        _ => false,
    }
}

fn wiki_stage_rule(book: &str) -> &'static str {
    match book {
        "tbox" => "1~28 범위의 정수여야 한다",
        "community" => "문자열 `3`·`3-B`·`4-A`·`4+` 모양이어야 한다 (/^[0-9]{1,2}(-[A-Z]|\\+)?$/)",
        "qaredi" => "문자열 `Q-0` 모양이어야 한다 (/^Q-[0-9]{1,2}$/)",
        _ => "모르는 책이다",
    }
}

fn wiki_describe_value(v: Option<&Value>) -> String {
    match v {
        None => "null".to_string(),
        Some(Value::Null) => "null".to_string(),
        Some(Value::Bool(_)) => "bool".to_string(),
        Some(Value::Number(n)) => {
            if n.is_i64() || n.is_u64() {
                "int".to_string()
            } else {
                "float".to_string()
            }
        }
        Some(Value::Array(_)) => "array".to_string(),
        Some(Value::Object(_)) => "array".to_string(),
        Some(Value::String(s)) => {
            if s.len() > 40 {
                format!("string({})", s.len())
            } else {
                format!("string \"{s}\"")
            }
        }
    }
}

fn wiki_dir(wiki_root: &Path, book: &str) -> Result<PathBuf, String> {
    if !wiki_is_book(book) {
        return Err("허용되지 않는 책입니다".to_string());
    }
    let want = wiki_root.join(book);
    let real = fs::canonicalize(&want)
        .map_err(|_| "위키 책 디렉터리를 찾을 수 없습니다".to_string())?;
    if !real.is_dir() {
        return Err("위키 책 디렉터리를 찾을 수 없습니다".to_string());
    }
    if real != want {
        return Err("위키 디렉터리 밖의 경로입니다".to_string());
    }
    Ok(real)
}

fn wiki_path_for(wiki_root: &Path, book: &str, slug: &str) -> Result<Option<PathBuf>, String> {
    if !wiki_is_valid_slug(slug) {
        return Err("허용되지 않는 글 이름입니다".to_string());
    }
    if slug == "index" {
        return Ok(None);
    }
    let base = wiki_dir(wiki_root, book)?;
    let path = base.join(format!("{slug}.json"));
    if !path.is_file() {
        return Ok(None);
    }
    let real = fs::canonicalize(&path)
        .map_err(|_| "위키 디렉터리 밖의 경로입니다".to_string())?;
    if !real.starts_with(&base) {
        return Err("위키 디렉터리 밖의 경로입니다".to_string());
    }
    Ok(Some(real))
}

fn wiki_page_exists(wiki_root: &Path, book: &str, slug: &str) -> bool {
    if !wiki_is_book(book) || !wiki_is_valid_slug(slug) {
        return false;
    }
    matches!(wiki_path_for(wiki_root, book, slug), Ok(Some(_)))
}

fn wiki_read_json_object_or_array(path: &Path) -> Result<Value, String> {
    let fname = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("file.json");
    let raw = fs::read_to_string(path).map_err(|_| format!("{fname} 을 읽을 수 없습니다"))?;
    let val: Value = serde_json::from_str(&raw)
        .map_err(|e| format!("{fname} 의 JSON 형식이 올바르지 않습니다: {e}"))?;
    if !json_depth_ok(&val, 0, 64) {
        return Err(format!("{fname} 의 JSON 깊이가 너무 깊습니다"));
    }
    if !val.is_object() && !val.is_array() {
        return Err(format!("{fname} 의 최상위가 객체가 아닙니다"));
    }
    Ok(val)
}

fn wiki_raw_index_rows(index: &Value) -> Option<Vec<(&Value, Option<&'static str>)>> {
    if let Some(arr) = index.as_array() {
        return Some(arr.iter().map(|r| (r, None)).collect());
    }
    let obj = index.as_object()?;
    let mut rows = Vec::new();
    let mut found = false;
    for &key in WIKI_INDEX_LIST_KEYS {
        if let Some(arr) = obj.get(key).and_then(Value::as_array) {
            found = true;
            let hint = match key {
                "guide" | "guides" => Some("guide"),
                "stage" | "stages" => Some("stage"),
                _ => None,
            };
            for r in arr {
                rows.push((r, hint));
            }
        }
    }
    if found {
        Some(rows)
    } else {
        None
    }
}

fn wiki_validate_index(index: &Value, book: &str) -> Vec<String> {
    let mut p = Vec::new();
    if let Some(obj) = index.as_object() {
        if let Some(t) = obj.get("title") {
            if !t.is_null() && !t.is_string() {
                p.push("title: 문자열이어야 한다".to_string());
            }
        }
        if let Some(s) = obj.get("summary") {
            if !s.is_null() && !s.is_string() {
                p.push("summary: 문자열이어야 한다".to_string());
            }
        }
    }

    let Some(rows) = wiki_raw_index_rows(index) else {
        p.push(format!(
            "글 목록을 찾을 수 없다 (최상위 배열이거나 {} 중 한 열쇠에 배열)",
            WIKI_INDEX_LIST_KEYS.join("·")
        ));
        return p;
    };

    let mut seen = HashSet::new();
    for (i, (row, _)) in rows.into_iter().enumerate() {
        let at = format!("entries[{i}]");
        let slug_val = if row.is_string() {
            Some(row)
        } else if let Some(obj) = row.as_object() {
            obj.get("slug")
        } else {
            None
        };
        let slug_str = slug_val.and_then(Value::as_str);
        let Some(slug) = slug_str.filter(|s| !s.is_empty() && wiki_is_valid_slug(s)) else {
            p.push(format!(
                "{at}.slug: 없거나 형태가 아니다 ({})",
                wiki_describe_value(slug_val)
            ));
            continue;
        };
        if !seen.insert(slug.to_string()) {
            p.push(format!("{at}.slug: 차례에 두 번 나온다 ({slug})"));
        }
        let Some(obj) = row.as_object() else {
            continue;
        };
        for key in ["title", "summary", "updated"] {
            if let Some(v) = obj.get(key) {
                if !v.is_string() {
                    p.push(format!("{at}.{key}: 문자열이어야 한다"));
                }
            }
        }
        if let Some(u) = obj.get("updated").and_then(Value::as_str) {
            if !u.is_empty() && !wiki_is_valid_date(u) {
                p.push(format!("{at}.updated: YYYY-MM-DD 형식이어야 한다"));
            }
        }
        if let Some(g) = obj.get("group") {
            if !g.as_str().is_some_and(|s| matches!(s, "guide" | "stage")) {
                p.push(format!("{at}.group: guide 또는 stage 여야 한다"));
            }
        }
        if let Some(st) = obj.get("stage") {
            if !st.is_null() && !wiki_valid_stage(book, Some(st)) {
                p.push(format!("{at}.stage: {}", wiki_stage_rule(book)));
            }
        }
    }

    p
}

fn wiki_load_index(wiki_root: &Path, book: &str) -> Result<Option<Value>, String> {
    let dir = wiki_dir(wiki_root, book)?;
    let path = dir.join("index.json");
    if !path.is_file() {
        return Ok(None);
    }
    let index = wiki_read_json_object_or_array(&path)?;
    let problems = wiki_validate_index(&index, book);
    if !problems.is_empty() {
        return Err(format!("index.json 구조 오류: {}", problems.join(" | ")));
    }
    Ok(Some(index))
}

fn wiki_index_entries(wiki_root: &Path, index: &Value, book: &str) -> Vec<(String, bool)> {
    let mut out = Vec::new();
    for (row, _) in wiki_raw_index_rows(index).unwrap_or_default() {
        let slug = if let Some(s) = row.as_str() {
            s
        } else {
            row.get("slug").and_then(Value::as_str).unwrap_or("")
        };
        if !wiki_is_valid_slug(slug) {
            continue;
        }
        out.push((slug.to_string(), wiki_page_exists(wiki_root, book, slug)));
    }
    out
}

fn wiki_has_entry(index: &Value, slug: &str) -> bool {
    for (row, _) in wiki_raw_index_rows(index).unwrap_or_default() {
        let s = if let Some(st) = row.as_str() {
            Some(st)
        } else {
            row.get("slug").and_then(Value::as_str)
        };
        if s == Some(slug) {
            return true;
        }
    }
    false
}

fn wiki_is_filled_str(v: Option<&Value>) -> bool {
    v.and_then(Value::as_str).is_some_and(|s| !s.is_empty())
}

fn wiki_validate_block(block: &Value, at: &str) -> Vec<String> {
    let mut p = Vec::new();
    let Some(obj) = block.as_object() else {
        return vec![format!("{at}: 객체가 아니다")];
    };
    let btype_val = obj.get("type");
    let Some(btype) = btype_val
        .and_then(Value::as_str)
        .filter(|t| WIKI_BLOCK_TYPES.contains(t))
    else {
        return vec![format!(
            "{at}.type: 모르는 블록 종류다 ({})",
            wiki_describe_value(btype_val)
        )];
    };

    match btype {
        "p" | "code" => {
            if !wiki_is_filled_str(obj.get("text")) {
                p.push(format!("{at}.text: 비어 있지 않은 문자열이어야 한다"));
            }
        }
        "list" | "steps" => {
            let Some(items) = obj.get("items").and_then(Value::as_array).filter(|a| !a.is_empty())
            else {
                p.push(format!("{at}.items: 비어 있지 않은 배열이어야 한다"));
                return p;
            };
            for (k, item) in items.iter().enumerate() {
                if !wiki_is_filled_str(Some(item)) {
                    p.push(format!(
                        "{at}.items[{k}]: 비어 있지 않은 문자열이어야 한다"
                    ));
                }
            }
        }
        "table" => {
            match obj.get("header").and_then(Value::as_array) {
                Some(header) if !header.is_empty() => {
                    for (k, cell) in header.iter().enumerate() {
                        if !cell.is_string() {
                            p.push(format!("{at}.header[{k}]: 문자열이어야 한다"));
                        }
                    }
                }
                _ => p.push(format!("{at}.header: 비어 있지 않은 배열이어야 한다")),
            }
            let Some(rows) = obj.get("rows").and_then(Value::as_array) else {
                p.push(format!("{at}.rows: 배열이어야 한다"));
                return p;
            };
            for (r, row) in rows.iter().enumerate() {
                let Some(cells) = row.as_array() else {
                    p.push(format!("{at}.rows[{r}]: 배열이어야 한다"));
                    continue;
                };
                for (c, cell) in cells.iter().enumerate() {
                    if !cell.is_string() {
                        p.push(format!("{at}.rows[{r}][{c}]: 문자열이어야 한다"));
                    }
                }
            }
        }
        "callout" => {
            let kind_ok = obj
                .get("kind")
                .and_then(Value::as_str)
                .is_some_and(|k| WIKI_CALLOUT_KINDS.contains(&k));
            if !kind_ok {
                p.push(format!(
                    "{at}.kind: {} 중 하나여야 한다",
                    WIKI_CALLOUT_KINDS.join("·")
                ));
            }
            if let Some(t) = obj.get("title") {
                if !t.is_string() {
                    p.push(format!("{at}.title: 문자열이어야 한다"));
                }
            }
            if !wiki_is_filled_str(obj.get("text")) {
                p.push(format!("{at}.text: 비어 있지 않은 문자열이어야 한다"));
            }
        }
        "terms" => {
            let Some(items) = obj.get("items").and_then(Value::as_array).filter(|a| !a.is_empty())
            else {
                p.push(format!("{at}.items: 비어 있지 않은 배열이어야 한다"));
                return p;
            };
            for (k, item) in items.iter().enumerate() {
                let one = format!("{at}.items[{k}]");
                let Some(iobj) = item.as_object() else {
                    p.push(format!("{one}: 객체가 아니다"));
                    continue;
                };
                if !wiki_is_filled_str(iobj.get("term")) {
                    p.push(format!("{one}.term: 비어 있지 않은 문자열이어야 한다"));
                }
                if !wiki_is_filled_str(iobj.get("easy")) {
                    p.push(format!("{one}.easy: 비어 있지 않은 문자열이어야 한다"));
                }
            }
        }
        "refs" => {
            let Some(items) = obj.get("items").and_then(Value::as_array).filter(|a| !a.is_empty())
            else {
                p.push(format!("{at}.items: 비어 있지 않은 배열이어야 한다"));
                return p;
            };
            for (k, item) in items.iter().enumerate() {
                let one = format!("{at}.items[{k}]");
                let Some(iobj) = item.as_object() else {
                    p.push(format!("{one}: 객체가 아니다"));
                    continue;
                };
                let doc_ok = iobj
                    .get("doc")
                    .and_then(Value::as_str)
                    .is_some_and(|d| WIKI_REF_DOCS.contains(&d));
                if !doc_ok {
                    p.push(format!(
                        "{one}.doc: {} 중 하나여야 한다",
                        WIKI_REF_DOCS.join("·")
                    ));
                }
                if !wiki_is_filled_str(iobj.get("where")) {
                    p.push(format!("{one}.where: 비어 있지 않은 문자열이어야 한다"));
                }
                if let Some(w) = iobj.get("what") {
                    if !w.is_string() {
                        p.push(format!("{one}.what: 문자열이어야 한다"));
                    }
                }
            }
        }
        "checklist" => {
            let Some(rounds) = obj
                .get("rounds")
                .and_then(Value::as_array)
                .filter(|a| !a.is_empty() && a.len() <= 8)
            else {
                p.push(format!("{at}.rounds: 1~8개의 배열이어야 한다"));
                return p;
            };
            for (k, r) in rounds.iter().enumerate() {
                if !wiki_is_filled_str(Some(r)) {
                    p.push(format!(
                        "{at}.rounds[{k}]: 비어 있지 않은 문자열이어야 한다"
                    ));
                }
            }
            let Some(items) = obj
                .get("items")
                .and_then(Value::as_array)
                .filter(|a| !a.is_empty() && a.len() <= 60)
            else {
                p.push(format!("{at}.items: 1~60개의 배열이어야 한다"));
                return p;
            };
            for (i, item) in items.iter().enumerate() {
                let iat = format!("{at}.items[{i}]");
                let Some(iobj) = item.as_object() else {
                    p.push(format!("{iat}: 객체여야 한다"));
                    continue;
                };
                if !wiki_is_filled_str(iobj.get("label")) {
                    p.push(format!("{iat}.label: 비어 있지 않은 문자열이어야 한다"));
                }
                match iobj.get("marks").and_then(Value::as_array) {
                    Some(marks) if marks.len() == rounds.len() => {
                        for (m, mark) in marks.iter().enumerate() {
                            if !mark
                                .as_str()
                                .is_some_and(|s| WIKI_CHECK_MARKS.contains(&s))
                            {
                                p.push(format!(
                                    "{iat}.marks[{m}]: {} 중 하나여야 한다",
                                    WIKI_CHECK_MARKS.join("·")
                                ));
                            }
                        }
                    }
                    _ => p.push(format!(
                        "{iat}.marks: 차수({})와 같은 개수의 배열이어야 한다",
                        rounds.len()
                    )),
                }
                match iobj.get("how").and_then(Value::as_array) {
                    Some(how) if !how.is_empty() => {
                        for (h, line) in how.iter().enumerate() {
                            if !wiki_is_filled_str(Some(line)) {
                                p.push(format!(
                                    "{iat}.how[{h}]: 비어 있지 않은 문자열이어야 한다"
                                ));
                            }
                        }
                    }
                    _ => p.push(format!(
                        "{iat}.how: 비어 있지 않은 배열이어야 한다 (어떻게 검토했나)"
                    )),
                }
                if let Some(code) = iobj.get("code") {
                    if !wiki_is_filled_str(Some(code)) {
                        p.push(format!(
                            "{iat}.code: (선택) 비어 있지 않은 문자열이어야 한다"
                        ));
                    }
                }
            }
        }
        "link" => {
            if !obj
                .get("slug")
                .and_then(Value::as_str)
                .is_some_and(|s| !s.is_empty() && wiki_is_valid_slug(s))
            {
                p.push(format!(
                    "{at}.slug: 없거나 형태가 아니다 (^[a-z0-9][a-z0-9-]{{0,39}}$)"
                ));
            }
            if let Some(lbl) = obj.get("label") {
                if !lbl.is_string() {
                    p.push(format!("{at}.label: 문자열이어야 한다"));
                }
            }
            if let Some(b) = obj.get("book") {
                if !b.as_str().is_some_and(wiki_is_book) {
                    p.push(format!(
                        "{at}.book: {} 중 하나여야 한다",
                        WIKI_BOOKS.join("·")
                    ));
                }
            }
        }
        _ => {}
    }

    p
}

fn wiki_validate_page(page: &Value, book: &str) -> Vec<String> {
    if !wiki_is_book(book) {
        return vec!["(책): 모르는 책이다".to_string()];
    }
    let Some(obj) = page.as_object() else {
        return vec!["(글): 객체가 아니다".to_string()];
    };
    let mut p = Vec::new();
    match obj.get("slug").and_then(Value::as_str) {
        Some(s) if !s.is_empty() && wiki_is_valid_slug(s) => {
            if s == "index" {
                p.push("slug: index 는 차례 파일 이름이라 글 이름으로 쓸 수 없다".to_string());
            } else if wiki_is_book(s) {
                p.push(format!(
                    "slug: 책 이름({})과 같은 이름은 쓸 수 없다",
                    WIKI_BOOKS.join("·")
                ));
            }
        }
        _ => p.push("slug: 없거나 형태가 아니다 (^[a-z0-9][a-z0-9-]{0,39}$)".to_string()),
    }
    if !wiki_is_filled_str(obj.get("title")) {
        p.push("title: 비어 있지 않은 문자열이어야 한다".to_string());
    }
    if let Some(s) = obj.get("summary") {
        if !s.is_string() {
            p.push("summary: 문자열이어야 한다".to_string());
        }
    }
    if let Some(u) = obj.get("updated") {
        if !u.as_str().is_some_and(wiki_is_valid_date) {
            p.push("updated: YYYY-MM-DD 형식이어야 한다".to_string());
        }
    }
    let group = obj.get("group").and_then(Value::as_str);
    match group {
        Some("stage") => {
            if !wiki_valid_stage(book, obj.get("stage")) {
                p.push(format!("stage: {}", wiki_stage_rule(book)));
            }
        }
        Some("guide") => {
            if let Some(st) = obj.get("stage") {
                if !st.is_null() {
                    p.push("stage: group 이 guide 인 글에는 단계 번호를 두지 않는다".to_string());
                }
            }
        }
        _ => p.push("group: guide 또는 stage 여야 한다".to_string()),
    }

    let Some(sections) = obj
        .get("sections")
        .and_then(Value::as_array)
        .filter(|a| !a.is_empty())
    else {
        p.push("sections: 비어 있지 않은 배열이어야 한다".to_string());
        return p;
    };

    let mut seen_ids = HashSet::new();
    for (i, sec) in sections.iter().enumerate() {
        let at = format!("sections[{i}]");
        let Some(sobj) = sec.as_object() else {
            p.push(format!("{at}: 객체가 아니다"));
            continue;
        };
        match sobj.get("id").and_then(Value::as_str) {
            Some(id) if !id.is_empty() && wiki_is_valid_id(id) => {
                if !seen_ids.insert(id.to_string()) {
                    p.push(format!("{at}.id: 같은 id 가 이미 있다 ({id})"));
                }
            }
            _ => p.push(format!(
                "{at}.id: 없거나 형태가 아니다 (^[a-z0-9-]{{1,40}}$)"
            )),
        }
        if !wiki_is_filled_str(sobj.get("heading")) {
            p.push(format!(
                "{at}.heading: 비어 있지 않은 문자열이어야 한다"
            ));
        }
        let Some(blocks) = sobj
            .get("blocks")
            .and_then(Value::as_array)
            .filter(|a| !a.is_empty())
        else {
            p.push(format!("{at}.blocks: 비어 있지 않은 배열이어야 한다"));
            continue;
        };
        for (j, block) in blocks.iter().enumerate() {
            p.extend(wiki_validate_block(block, &format!("{at}.blocks[{j}]")));
        }
    }

    p
}

fn wiki_load_page(wiki_root: &Path, book: &str, slug: &str) -> Result<Option<Value>, String> {
    let Some(path) = wiki_path_for(wiki_root, book, slug)? else {
        return Ok(None);
    };
    let page = wiki_read_json_object_or_array(&path)?;
    if !page.is_object() {
        let fname = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("file.json");
        return Err(format!("{fname} 의 최상위가 객체가 아닙니다"));
    }
    let mut problems = wiki_validate_page(&page, book);
    if page.get("slug").and_then(Value::as_str) != Some(slug) {
        problems.push(format!(
            "slug: 파일 이름({slug})과 글 안의 slug 가 다르다"
        ));
    }
    if !problems.is_empty() {
        return Err(format!("{slug}.json 구조 오류: {}", problems.join(" | ")));
    }
    Ok(Some(page))
}

fn wiki_all_slugs(wiki_root: &Path, book: &str) -> Result<Vec<String>, String> {
    let dir = wiki_dir(wiki_root, book)?;
    let entries = fs::read_dir(&dir).map_err(|_| "위키 책 디렉터리를 읽을 수 없습니다".to_string())?;
    let mut slugs = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|s| s.to_str()) != Some("json") {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        if stem != "index" && wiki_is_valid_slug(stem) {
            slugs.push(stem.to_string());
        }
    }
    slugs.sort();
    Ok(slugs)
}

fn wiki_check_stage_table(path: &Path) -> Result<Vec<(String, String, usize)>, String> {
    let raw = fs::read_to_string(path).map_err(|_| "읽을 수 없다".to_string())?;
    let mut in_zero = false;
    let mut header: Option<Vec<String>> = None;
    let mut rows: Vec<(Vec<String>, usize)> = Vec::new();

    for (n, line) in raw.lines().enumerate() {
        let line_trimmed = line.trim_end_matches('\r');
        if let Some(after_hash) = line_trimmed.strip_prefix("##") {
            let ws_skipped = after_hash.trim_start();
            if !after_hash.is_empty()
                && after_hash.as_bytes()[0].is_ascii_whitespace()
                && ws_skipped.starts_with("0.")
            {
                in_zero = true;
                continue;
            }
            if in_zero && !after_hash.is_empty() && after_hash.as_bytes()[0].is_ascii_whitespace() {
                break;
            }
        }
        if !in_zero {
            continue;
        }
        let t = line_trimmed.trim();
        if t.is_empty() || !t.starts_with('|') {
            if header.is_some() {
                break;
            }
            continue;
        }
        let replaced = t.trim_matches('|').replace("\\|", "\x00");
        let cells: Vec<String> = replaced
            .split('|')
            .map(|c| c.replace('\x00', "|").trim().to_string())
            .collect();
        if header.is_none() {
            header = Some(cells);
            continue;
        }
        let first = cells.first().map(String::as_str).unwrap_or("");
        let is_sep = {
            let s = first.strip_prefix(':').unwrap_or(first);
            let s = s.strip_suffix(':').unwrap_or(s);
            s.len() >= 3 && s.bytes().all(|b| b == b'-')
        };
        if is_sep {
            continue;
        }
        rows.push((cells, n + 1));
    }

    let Some(hdr) = header else {
        return Err("「## 0.」 장에서 표를 찾지 못했다".to_string());
    };
    let stage_col = hdr.iter().position(|c| c == "단계");
    let status_col = hdr.iter().position(|c| c == "상태");
    let (Some(sc), Some(stc)) = (stage_col, status_col) else {
        return Err(format!(
            "0장 표 머리줄에 「단계」·「상태」 칸이 없다 ({})",
            hdr.join(" | ")
        ));
    };

    Ok(rows
        .into_iter()
        .map(|(cells, line_no)| {
            (
                cells.get(sc).cloned().unwrap_or_default(),
                cells.get(stc).cloned().unwrap_or_default(),
                line_no,
            )
        })
        .collect())
}

fn wiki_check_stage_of(book: &str, cell: &str) -> Option<String> {
    let cleaned = cell.replace("**", "").replace('`', "");
    let c = cleaned.trim();
    match book {
        "tbox" => {
            if (1..=2).contains(&c.len()) && c.bytes().all(|b| b.is_ascii_digit()) {
                let n: i64 = c.parse().ok()?;
                if (1..=28).contains(&n) {
                    return Some(n.to_string());
                }
            }
            None
        }
        "community" => {
            if wiki_valid_stage("community", Some(&Value::String(c.to_string()))) {
                Some(c.to_string())
            } else {
                None
            }
        }
        "qaredi" => {
            let after_q = c.strip_prefix("Q-")?;
            let digits = after_q.bytes().take_while(|b| b.is_ascii_digit()).count();
            if !(1..=2).contains(&digits) {
                return None;
            }
            let rest = &after_q[digits..];
            if rest.is_empty() || rest.chars().next().is_some_and(char::is_whitespace) {
                let stage = format!("Q-{}", &after_q[..digits]);
                if wiki_valid_stage("qaredi", Some(&Value::String(stage.clone()))) {
                    return Some(stage);
                }
            }
            None
        }
        _ => None,
    }
}

fn wiki_missing_exception(book: &str, key: &str) -> Option<&'static str> {
    match (book, key) {
        ("tbox", "19" | "20" | "21" | "22" | "23" | "24" | "25") => {
            Some("구매·재고 모듈 — 27단계에서 제거(글도 함께 지움)")
        }
        ("community", "0") => Some("통합 전 별도 앱의 설계 단계 — 그 저장소·코드는 버림(2026-09-22)"),
        ("community", "1") => Some("통합 전 별도 앱의 골격 — 코드 버림(2026-09-22)"),
        ("community", "2") => Some("통합 전 별도 앱의 게시판 — 코드 버림(2026-09-22)"),
        _ => None,
    }
}

fn wiki_site_covered_by(key: &str) -> Option<(&'static str, &'static [&'static str])> {
    match key {
        "Q-2" => Some(("community", &["3", "3-B"])),
        "Q-3" => Some(("community", &["4-A", "4-B", "4-C", "4-D"])),
        _ => None,
    }
}

pub async fn cmd_wiki_check(args: &[String]) -> i32 {
    let repo_root = detect_repo_root(option_val(args, "root"), "wiki");
    let wiki_root = match fs::canonicalize(repo_root.join("wiki")) {
        Ok(p) if p.is_dir() => p,
        _ => {
            eprintln!("[오류] 위키 디렉터리를 찾을 수 없습니다");
            return 2;
        }
    };

    println!("== 위키 구조 검사 : {} ==", wiki_root.display());

    let mut problems: Vec<String> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();
    macro_rules! add_problem {
        ($file:expr, $where_:expr, $what:expr $(,)?) => {
            problems.push(format!("{} : {} — {}", $file, $where_, $what))
        };
    }

    if let Ok(entries) = fs::read_dir(&wiki_root) {
        let mut stray_names: Vec<String> = entries
            .flatten()
            .filter_map(|e| {
                let p = e.path();
                if p.is_file() && p.extension().and_then(|s| s.to_str()) == Some("json") {
                    p.file_name().map(|n| n.to_string_lossy().into_owned())
                } else {
                    None
                }
            })
            .collect();
        stray_names.sort();
        for name in stray_names {
            add_problem!(
                &name,
                "(wiki/ 바로 아래)",
                &format!(
                    "책 디렉터리({}) 밖이라 어느 주소로도 닿지 않는다 — 책 안으로 옮긴다",
                    WIKI_BOOKS.join("·")
                ),
            );
        }
    }

    let mut stage_slugs: HashMap<&str, HashMap<String, String>> = HashMap::new();
    let mut total_files = 0usize;
    let mut total_ok = 0usize;
    let mut total_index = 0usize;

    for &book in WIKI_BOOKS {
        stage_slugs.insert(book, HashMap::new());
        println!("\n-- 책 {book} --");

        let dir = match wiki_dir(&wiki_root, book) {
            Ok(d) => d,
            Err(e) => {
                add_problem!(&format!("{book}/"), "(책)", &e);
                continue;
            }
        };

        let mut index: Option<Value> = None;
        let mut index_entries_count = 0usize;
        let mut index_slugs: Vec<String> = Vec::new();

        if !dir.join("index.json").is_file() {
            warnings.push(format!(
                "{book}/index.json : (파일) — 차례가 없다. 차례 화면은 \"아직 글이 없습니다\" 를 보여 준다"
            ));
        } else {
            match wiki_load_index(&wiki_root, book) {
                Ok(Some(idx)) => {
                    let entries = wiki_index_entries(&wiki_root, &idx, book);
                    index_entries_count = entries.len();
                    for (slug, exists) in &entries {
                        index_slugs.push(slug.clone());
                        if !exists {
                            add_problem!(
                                &format!("{book}/index.json"),
                                slug,
                                "차례에 있는데 글 파일이 없다",
                            );
                        }
                    }
                    index = Some(idx);
                }
                Ok(None) => {}
                Err(e) => add_problem!(&format!("{book}/index.json"), "(파일)", &e),
            }
        }

        let slugs = wiki_all_slugs(&wiki_root, book).unwrap_or_default();
        let mut ok_count = 0usize;

        for slug in &slugs {
            let file = format!("{book}/{slug}.json");
            if !index_slugs.is_empty() && !index_slugs.contains(slug) {
                warnings.push(format!(
                    "{file} : (글) — 차례(index.json)에 없다 — 링크·이전/다음에서 빠진다"
                ));
            }
            let page = match wiki_load_page(&wiki_root, book, slug) {
                Ok(Some(p)) => p,
                Ok(None) => {
                    add_problem!(&file, "(글)", "파일을 열 수 없다");
                    continue;
                }
                Err(msg) => {
                    let prefix = format!("{slug}.json 구조 오류: ");
                    let trimmed = msg.strip_prefix(&prefix).unwrap_or(&msg);
                    for line in trimmed.split(" | ") {
                        problems.push(format!("{file} : {line}"));
                    }
                    continue;
                }
            };
            ok_count += 1;

            if page.get("group").and_then(Value::as_str) == Some("stage")
                && wiki_valid_stage(book, page.get("stage"))
            {
                let key = match page.get("stage") {
                    Some(Value::Number(n)) => n.to_string(),
                    Some(Value::String(s)) => s.clone(),
                    _ => String::new(),
                };
                if let Some(map) = stage_slugs.get_mut(book) {
                    if let Some(existing) = map.get(&key) {
                        add_problem!(
                            &file,
                            "stage",
                            &format!("같은 단계 번호({key})의 글이 이미 있다 — {existing}"),
                        );
                    } else {
                        map.insert(key, slug.clone());
                    }
                }
            }

            if let Some(sections) = page.get("sections").and_then(Value::as_array) {
                for (si, section) in sections.iter().enumerate() {
                    let Some(blocks) = section.get("blocks").and_then(Value::as_array) else {
                        continue;
                    };
                    for (bi, block) in blocks.iter().enumerate() {
                        let where_ = format!("sections[{si}].blocks[{bi}]");
                        let btype = block.get("type").and_then(Value::as_str).unwrap_or("");
                        if btype == "link" {
                            if let Some(target) = block.get("slug").and_then(Value::as_str) {
                                let target_book =
                                    block.get("book").and_then(Value::as_str).unwrap_or(book);
                                let target_idx = if target_book == book {
                                    index.clone()
                                } else {
                                    wiki_load_index(&wiki_root, target_book).ok().flatten()
                                };
                                match target_idx {
                                    Some(ref tidx) if wiki_has_entry(tidx, target) => {
                                        if !wiki_page_exists(&wiki_root, target_book, target) {
                                            warnings.push(format!(
                                                "{file} : {where_} — 링크 대상 {target_book}/{target} 의 글 파일이 없다"
                                            ));
                                        }
                                    }
                                    _ => {
                                        warnings.push(format!(
                                            "{file} : {where_} — 링크 대상 {target_book}/{target} 이 차례에 없다 — 글자로만 나온다"
                                        ));
                                    }
                                }
                            }
                        } else if btype == "table" {
                            if let (Some(header), Some(rows)) = (
                                block.get("header").and_then(Value::as_array),
                                block.get("rows").and_then(Value::as_array),
                            ) {
                                let cols = header.len();
                                for (ri, row) in rows.iter().enumerate() {
                                    if let Some(cells) = row.as_array() {
                                        if cells.len() != cols {
                                            warnings.push(format!(
                                                "{file} : {where_}.rows[{ri}] — 칸 수가 머리글과 다르다 ({} ≠ {cols})",
                                                cells.len()
                                            ));
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        println!("글 파일 {}개, 차례 항목 {}개", slugs.len(), index_entries_count);
        total_files += slugs.len();
        total_ok += ok_count;
        total_index += index_entries_count;
    }

    println!("\n-- 빠진 글 검사 (STAGES 0장 ✅ × 위키 단계 글) --");
    let stages_sources = [
        ("tbox", repo_root.join("STAGES.md")),
        (
            "community",
            repo_root.join("docs/server-context/community/STAGES.md"),
        ),
        ("qaredi", repo_root.join("docs/server-context/STAGES.md")),
    ];

    for (book, fallback_path) in stages_sources {
        let mut path = fallback_path;
        if book != "tbox" {
            let live_opt = fs::canonicalize(&repo_root)
                .ok()
                .and_then(|r| r.parent().map(|p| p.to_path_buf()))
                .map(|parent| {
                    if book == "community" {
                        parent.join("community/STAGES.md")
                    } else {
                        parent.join("STAGES.md")
                    }
                });
            if let Some(live) = live_opt.filter(|p| p.is_file()) {
                path = live;
            } else {
                println!(
                    "  · {book}: 서버 부모 문서 없음 — Git 전달 사본으로 검사합니다."
                );
            }
        }

        let shown = format!(
            "{book} ← {}",
            fs::canonicalize(&path)
                .unwrap_or_else(|_| path.clone())
                .display()
        );
        if !path.is_file() {
            add_problem!(&shown, "(STAGES)", "파일이 없다 — 빠진 글 검사를 할 수 없다");
            continue;
        }
        let table = match wiki_check_stage_table(&path) {
            Ok(t) => t,
            Err(e) => {
                add_problem!(&shown, "(STAGES 0장)", &e);
                continue;
            }
        };

        let mut done = 0usize;
        let mut seen = HashSet::new();
        for (cell, status, line_no) in &table {
            let Some(stage_key) = wiki_check_stage_of(book, cell) else {
                continue;
            };
            if !status.contains('✅') {
                continue;
            }
            if !seen.insert(stage_key.clone()) {
                continue;
            }
            done += 1;

            if let Some(reason) = wiki_missing_exception(book, &stage_key) {
                println!("  · {book} {stage_key} — 예외: {reason}");
                continue;
            }
            if book == "qaredi" {
                if let Some((other_book, other_stages)) = wiki_site_covered_by(&stage_key) {
                    let map = stage_slugs.get(other_book);
                    let lack: Vec<&str> = other_stages
                        .iter()
                        .copied()
                        .filter(|&s| !map.is_some_and(|m| m.contains_key(s)))
                        .collect();
                    if lack.is_empty() {
                        println!(
                            "  · qaredi {stage_key} — {other_book} 책의 {} 글이 맡는다 (전부 있음)",
                            other_stages.join("·")
                        );
                    } else {
                        add_problem!(
                            &format!("{shown}:{line_no}"),
                            &stage_key,
                            &format!(
                                "완료인데 이 단계를 맡는 {other_book} 글이 없다 — {}",
                                lack.join("·")
                            ),
                        );
                    }
                    continue;
                }
            }
            if !stage_slugs
                .get(book)
                .is_some_and(|m| m.contains_key(&stage_key))
            {
                add_problem!(
                    &format!("{shown}:{line_no}"),
                    &stage_key,
                    &format!("완료(✅)인데 {book} 책에 이 단계 글이 없다"),
                );
            }
        }
        println!(
            "  {book} : 0장 표 {}줄 중 완료 단계 {done}개 대조",
            table.len()
        );
    }

    println!(
        "\n책 {}권 · 글 파일 {}개 · 차례 항목 {}개",
        WIKI_BOOKS.len(),
        total_files,
        total_index
    );

    if !warnings.is_empty() {
        println!("\n-- 경고 {}건 (화면은 뜬다) --", warnings.len());
        for w in &warnings {
            println!("  ! {w}");
        }
    }

    if !problems.is_empty() {
        println!(
            "\n-- 문제 {}건 (그 글은 500 이 되거나, 끝난 단계의 글이 없다) --",
            problems.len()
        );
        for p in &problems {
            println!("  x {p}");
        }
        println!("\n결과: 실패 — 위 문제를 고치기 전엔 커밋 금지");
        return EXIT_FAIL;
    }

    println!(
        "\n결과: 통과 (구조 문제 0건 · 빠진 글 0건, 글 {total_ok}편)"
    );
    EXIT_OK
}

// ─── 6. community_asset_version.php (no .env / no DB) ────────────────────────

#[derive(Copy, Clone, PartialEq, Eq)]
enum AssetMode {
    Write,
    Check,
    Print,
}

fn collect_community_js(root_dir: &Path, cur: &Path, out: &mut Vec<String>) -> Result<(), String> {
    let entries =
        fs::read_dir(cur).map_err(|e| format!("폴더 읽기 실패({}): {e}", cur.display()))?;
    for entry_res in entries {
        let entry = match entry_res {
            Ok(e) => e,
            Err(_) => continue,
        };
        let path = entry.path();
        let path_slash = path.to_string_lossy().replace('\\', "/");
        if path_slash.contains("/vendor/excalidraw/") || path_slash.ends_with("/vendor/excalidraw")
        {
            continue;
        }
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_dir() {
            collect_community_js(root_dir, &path, out)?;
        } else if path.is_file() && path.extension().and_then(|s| s.to_str()) == Some("js") {
            if let Ok(rel) = path.strip_prefix(root_dir) {
                out.push(rel.to_string_lossy().replace('\\', "/"));
            }
        }
    }
    Ok(())
}

fn is_js_word(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn skip_js_comment_or_string(b: &[u8], i: usize) -> Option<usize> {
    if b[i..].starts_with(b"//") {
        let mut j = i + 2;
        while j < b.len() && b[j] != b'\n' {
            j += 1;
        }
        return Some(j);
    }
    if b[i..].starts_with(b"/*") {
        let mut j = i + 2;
        while j + 1 < b.len() {
            if b[j] == b'*' && b[j + 1] == b'/' {
                return Some(j + 2);
            }
            j += 1;
        }
        return None;
    }
    let q = b[i];
    if q == b'"' || q == b'\'' || q == b'`' {
        let mut j = i + 1;
        while j < b.len() {
            if b[j] == b'\\' {
                j += 2;
                continue;
            }
            if b[j] == q {
                return Some(j + 1);
            }
            j += 1;
        }
        return None;
    }
    None
}

fn skip_ws(b: &[u8], mut i: usize) -> usize {
    while i < b.len() && matches!(b[i], b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c) {
        i += 1;
    }
    i
}

/// Parses `(['"])(\.\.?/[^'"?]+\.js)(?:\?([^'"]*))?\2` starting at `q_idx`.
/// Returns `(quote_char, rel_path, end_after_closing_quote)`.
fn parse_rel_js_literal(b: &[u8], q_idx: usize) -> Option<(u8, String, usize)> {
    let q = *b.get(q_idx)?;
    if q != b'\'' && q != b'"' {
        return None;
    }
    let mut k = q_idx + 1;
    let rel_start = k;
    let mut query_start: Option<usize> = None;
    while k < b.len() {
        let ch = b[k];
        if ch == b'?' && query_start.is_none() {
            query_start = Some(k);
            k += 1;
            continue;
        }
        if ch == b'\'' || ch == b'"' {
            if ch != q {
                return None;
            }
            let rel_end = query_start.unwrap_or(k);
            let rel = std::str::from_utf8(b.get(rel_start..rel_end)?).ok()?;
            if !(rel.starts_with("./") || rel.starts_with("../")) || !rel.ends_with(".js") {
                return None;
            }
            let after_dot = if let Some(s) = rel.strip_prefix("./") {
                s
            } else {
                rel.strip_prefix("../")?
            };
            if after_dot.len() <= 3 {
                return None;
            }
            return Some((q, rel.to_string(), k + 1));
        }
        k += 1;
    }
    None
}

struct ImportMatch {
    start: usize,
    end: usize,
    prefix: String,
    quote: char,
    spec: String,
}

fn find_supported_imports(src: &str) -> Vec<ImportMatch> {
    let b = src.as_bytes();
    let mut matches = Vec::new();
    let mut i = 0usize;

    while i < b.len() {
        if let Some(next_i) = skip_js_comment_or_string(b, i) {
            i = next_i;
            continue;
        }

        // Case 1 & 2: line-start `import` / `export`
        let at_line_start = i == 0 || b[i - 1] == b'\n';
        if at_line_start {
            // Case 1: `^import\s*` + rel js literal
            if b[i..].starts_with(b"import") {
                let q_idx = skip_ws(b, i + 6);
                if let Some((q, spec, end)) = parse_rel_js_literal(b, q_idx) {
                    let prefix = std::str::from_utf8(&b[i..q_idx]).unwrap_or("").to_string();
                    matches.push(ImportMatch {
                        start: i,
                        end,
                        prefix,
                        quote: q as char,
                        spec,
                    });
                    i = end;
                    continue;
                }
            }

            // Case 2: `^(?:import|export)\b[^;'"`]*?\bfrom\s*` + rel js literal
            let kw_len = if b[i..].starts_with(b"import")
                && !b.get(i + 6).copied().is_some_and(is_js_word)
            {
                Some(6)
            } else if b[i..].starts_with(b"export")
                && !b.get(i + 6).copied().is_some_and(is_js_word)
            {
                Some(6)
            } else {
                None
            };
            if let Some(kl) = kw_len {
                let mut k = i + kl;
                let mut matched_from: Option<(u8, String, usize, usize)> = None;
                while k < b.len() {
                    if matches!(b[k], b';' | b'\'' | b'"' | b'`') {
                        break;
                    }
                    let word_boundary_before = k == 0 || !is_js_word(b[k - 1]);
                    if word_boundary_before
                        && b[k..].starts_with(b"from")
                        && !b.get(k + 4).copied().is_some_and(is_js_word)
                    {
                        let q_idx = skip_ws(b, k + 4);
                        if let Some((q, spec, end)) = parse_rel_js_literal(b, q_idx) {
                            matched_from = Some((q, spec, end, q_idx));
                            break;
                        }
                    }
                    k += 1;
                }
                if let Some((q, spec, end, q_idx)) = matched_from {
                    let prefix = std::str::from_utf8(&b[i..q_idx]).unwrap_or("").to_string();
                    matches.push(ImportMatch {
                        start: i,
                        end,
                        prefix,
                        quote: q as char,
                        spec,
                    });
                    i = end;
                    continue;
                }
            }
        }

        let word_before = i == 0 || !is_js_word(b[i - 1]);

        // Case 3: `\bimport\s*\(\s*(?=['"][^'"]+['"]\s*\))`
        if word_before
            && b[i..].starts_with(b"import")
            && !b.get(i + 6).copied().is_some_and(is_js_word)
        {
            let p_idx = skip_ws(b, i + 6);
            if b.get(p_idx) == Some(&b'(') {
                let q_idx = skip_ws(b, p_idx + 1);
                if let Some((q, spec, end)) = parse_rel_js_literal(b, q_idx) {
                    let close_idx = skip_ws(b, end);
                    if b.get(close_idx) == Some(&b')') {
                        let prefix = std::str::from_utf8(&b[i..q_idx]).unwrap_or("").to_string();
                        matches.push(ImportMatch {
                            start: i,
                            end,
                            prefix,
                            quote: q as char,
                            spec,
                        });
                        i = end;
                        continue;
                    }
                }
            }
        }

        // Case 4: `\bcreateModuleImporter\s*\(\s*(?=['"][^'"]+['"]\s*,\s*import\.meta\.url\s*\))`
        if word_before
            && b[i..].starts_with(b"createModuleImporter")
            && !b.get(i + 20).copied().is_some_and(is_js_word)
        {
            let p_idx = skip_ws(b, i + 20);
            if b.get(p_idx) == Some(&b'(') {
                let q_idx = skip_ws(b, p_idx + 1);
                if let Some((q, spec, end)) = parse_rel_js_literal(b, q_idx) {
                    let comma_idx = skip_ws(b, end);
                    if b.get(comma_idx) == Some(&b',') {
                        let meta_idx = skip_ws(b, comma_idx + 1);
                        if b[meta_idx..].starts_with(b"import.meta.url") {
                            let close_idx = skip_ws(b, meta_idx + 15);
                            if b.get(close_idx) == Some(&b')') {
                                let prefix =
                                    std::str::from_utf8(&b[i..q_idx]).unwrap_or("").to_string();
                                matches.push(ImportMatch {
                                    start: i,
                                    end,
                                    prefix,
                                    quote: q as char,
                                    spec,
                                });
                                i = end;
                                continue;
                            }
                        }
                    }
                }
            }
        }

        i += 1;
    }

    matches
}

fn normalized_js(src: &str) -> String {
    let matches = find_supported_imports(src);
    if matches.is_empty() {
        return src.to_string();
    }
    let mut out = String::with_capacity(src.len());
    let mut last = 0;
    for m in matches {
        out.push_str(&src[last..m.start]);
        out.push_str(&m.prefix);
        out.push(m.quote);
        out.push_str(&m.spec);
        out.push(m.quote);
        last = m.end;
    }
    out.push_str(&src[last..]);
    out
}

fn has_unsupported_module_helper(rest: &str) -> bool {
    let b = rest.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if let Some(next_i) = skip_js_comment_or_string(b, i) {
            i = next_i;
            continue;
        }
        let word_before = i == 0 || !is_js_word(b[i - 1]);
        if word_before
            && b[i..].starts_with(b"createModuleImporter")
            && !b.get(i + 20).copied().is_some_and(is_js_word)
        {
            let mut k = skip_ws(b, i + 20);
            if b[k..].starts_with(b"?.") {
                k = skip_ws(b, k + 2);
            }
            if b.get(k) == Some(&b'(') {
                return true;
            }
        }
        i += 1;
    }
    false
}

fn find_bare_rel_js(rest: &str) -> Vec<String> {
    let b = rest.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\'' || b[i] == b'"' {
            if b[i + 1..].starts_with(b"./") || b[i + 1..].starts_with(b"../") {
                let mut k = i + 1;
                let mut qpos: Option<usize> = None;
                let mut end_q: Option<usize> = None;
                while k < b.len() {
                    if b[k] == b'?' && qpos.is_none() {
                        qpos = Some(k);
                        k += 1;
                        continue;
                    }
                    if b[k] == b'\'' || b[k] == b'"' {
                        end_q = Some(k);
                        break;
                    }
                    k += 1;
                }
                if let Some(eq) = end_q {
                    let path_end = qpos.unwrap_or(eq);
                    if let Ok(path_part) = std::str::from_utf8(&b[i + 1..path_end]) {
                        let after = path_part
                            .strip_prefix("./")
                            .or_else(|| path_part.strip_prefix("../"))
                            .unwrap_or("");
                        if (path_part.ends_with(".js") && after.len() > 3)
                            || (path_part.ends_with(".json") && after.len() > 5)
                        {
                            out.push(rest[i..=eq].to_string());
                            i = eq + 1;
                            continue;
                        }
                    }
                }
            }
        }
        i += 1;
    }
    out
}

fn is_vendor_rel(rel: &str) -> bool {
    rel.starts_with("vendor/")
}

fn resolve_rel_js(from: &str, spec: &str) -> Option<String> {
    let dir_part = match from.rfind('/') {
        Some(idx) => &from[..idx],
        None => "",
    };
    let mut parts: Vec<&str> = dir_part.split('/').filter(|s| !s.is_empty()).collect();
    for seg in spec.split('/') {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." {
            parts.pop()?;
            continue;
        }
        parts.push(seg);
    }
    Some(parts.join("/"))
}

fn rewrite_imports_and_check<'a, F>(
    label: &str,
    src: &str,
    resolve_ver: F,
    problems: &mut Vec<String>,
    imports_count: &mut usize,
) -> String
where
    F: Fn(&str) -> Result<&'a str, String> + Copy,
{
    let matches = find_supported_imports(src);
    let mut want = String::with_capacity(src.len());
    let mut rest = String::with_capacity(src.len());
    let mut last = 0;

    for m in matches {
        *imports_count += 1;
        want.push_str(&src[last..m.start]);
        rest.push_str(&src[last..m.start]);
        match resolve_ver(&m.spec) {
            Ok(ver) => {
                want.push_str(&m.prefix);
                want.push(m.quote);
                want.push_str(&m.spec);
                want.push_str("?v=");
                want.push_str(ver);
                want.push(m.quote);
            }
            Err(err_msg) => {
                problems.push(err_msg);
                want.push_str(&src[m.start..m.end]);
            }
        }
        last = m.end;
    }
    want.push_str(&src[last..]);
    rest.push_str(&src[last..]);

    if has_unsupported_module_helper(&rest) {
        problems.push(format!(
            "{label}: 재시도 import는 고정 상대 JS 경로와 import.meta.url만 허용한다"
        ));
    }
    for bare in find_bare_rel_js(&rest) {
        problems.push(format!(
            "{label}: import 문으로 보이지 않는 상대 경로 — {bare} (정적 import/export 또는 문자열 리터럴 import()만 버전을 찍는다)"
        ));
    }
    want
}

pub async fn cmd_asset_version(args: &[String]) -> i32 {
    let mut mode = AssetMode::Write;
    let mut explicit_root: Option<&str> = None;
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        match a {
            "--check" => mode = AssetMode::Check,
            "--write" => mode = AssetMode::Write,
            "--print" => mode = AssetMode::Print,
            "--root" => {
                let Some(val) = args.get(i + 1) else {
                    eprintln!("쓰는 법: php scripts/community_asset_version.php [--check|--print] [--root <앱 폴더>]");
                    return 2;
                };
                explicit_root = Some(val.as_str());
                i += 1;
            }
            _ if a.starts_with("--root=") => {
                explicit_root = Some(&a["--root=".len()..]);
            }
            _ => {
                eprintln!("쓰는 법: php scripts/community_asset_version.php [--check|--print] [--root <앱 폴더>]");
                return 2;
            }
        }
        i += 1;
    }

    let root = detect_repo_root(explicit_root, "public/assets/community");
    let dir = root.join("public/assets/community");
    if !dir.is_dir() {
        eprintln!("커뮤니티 부품 폴더가 없다: {}", dir.display());
        return 2;
    }

    let mut files = Vec::new();
    if let Err(e) = collect_community_js(&dir, &dir, &mut files) {
        eprintln!("{e}");
        return 2;
    }
    files.sort();

    let mut content: BTreeMap<String, String> = BTreeMap::new();
    for rel in &files {
        let path = dir.join(rel);
        let Ok(s) = fs::read_to_string(&path) else {
            eprintln!("읽을 수 없다: {rel}");
            return 2;
        };
        content.insert(rel.clone(), s);
    }

    let mut hv = Sha256::new();
    for rel in &files {
        if is_vendor_rel(rel) {
            hv.update(rel.as_bytes());
            hv.update(b"\0");
            hv.update(normalized_js(&content[rel]).as_bytes());
            hv.update(b"\0");
        }
    }
    let vendor_ver_full = hex::encode(hv.finalize());
    let vendor_ver = &vendor_ver_full[..12];

    let mut ha = Sha256::new();
    ha.update(b"pm=");
    ha.update(vendor_ver.as_bytes());
    ha.update(b"\0");
    for rel in &files {
        if !is_vendor_rel(rel) {
            ha.update(rel.as_bytes());
            ha.update(b"\0");
            ha.update(normalized_js(&content[rel]).as_bytes());
            ha.update(b"\0");
        }
    }
    let app_ver_full = hex::encode(ha.finalize());
    let app_ver = &app_ver_full[..12];

    if mode == AssetMode::Print {
        println!("app={app_ver}\npm={vendor_ver}");
        return EXIT_OK;
    }

    let file_set: HashSet<&str> = files.iter().map(String::as_str).collect();
    let mut problems: Vec<String> = Vec::new();
    let mut changed: Vec<String> = Vec::new();
    let mut imports_count = 0usize;

    for rel in &files {
        let src = &content[rel];
        let want = rewrite_imports_and_check(
            rel,
            src,
            |spec| {
                let Some(target) = resolve_rel_js(rel, spec) else {
                    return Err(format!("{rel}: 가리키는 파일이 없다 — {spec}"));
                };
                if !file_set.contains(target.as_str()) {
                    return Err(format!("{rel}: 가리키는 파일이 없다 — {spec}"));
                }
                if is_vendor_rel(rel) && !is_vendor_rel(&target) {
                    return Err(format!("{rel}: vendor 가 우리 부품을 부른다 — {spec}"));
                }
                Ok(if is_vendor_rel(&target) {
                    vendor_ver
                } else {
                    app_ver
                })
            },
            &mut problems,
            &mut imports_count,
        );
        if want != *src {
            changed.push(rel.clone());
            if mode == AssetMode::Write {
                if fs::write(dir.join(rel), want.as_bytes()).is_err() {
                    eprintln!("쓸 수 없다: {rel}");
                    return 2;
                }
            }
        }
    }

    let mut outside = 0usize;
    for entry in ["messenger.js"] {
        let path = root.join("public/assets").join(entry);
        if !path.is_file() {
            problems.push(format!("{entry}: 커뮤니티 부품을 부르는 진입 파일이 없다"));
            continue;
        }
        let Ok(src) = fs::read_to_string(&path) else {
            eprintln!("읽을 수 없다: {entry}");
            return 2;
        };
        outside += 1;
        let want = rewrite_imports_and_check(
            entry,
            &src,
            |spec| {
                let Some(rest) = spec.strip_prefix("./community/") else {
                    return Err(format!("{entry}: 커뮤니티 부품이 아닌 상대 import — {spec}"));
                };
                let Some(target) = resolve_rel_js("entry.js", &format!("./{rest}")) else {
                    return Err(format!("{entry}: 가리키는 파일이 없다 — {spec}"));
                };
                if !file_set.contains(target.as_str()) {
                    return Err(format!("{entry}: 가리키는 파일이 없다 — {spec}"));
                }
                Ok(if is_vendor_rel(&target) {
                    vendor_ver
                } else {
                    app_ver
                })
            },
            &mut problems,
            &mut imports_count,
        );
        if want != src {
            changed.push(format!("../{entry}"));
            if mode == AssetMode::Write && fs::write(&path, want.as_bytes()).is_err() {
                eprintln!("쓸 수 없다: {entry}");
                return 2;
            }
        }
    }

    println!(
        "부품 버전 {app_ver} · ProseMirror 버전 {vendor_ver} · 파일 {}개 · 상대 import {imports_count}개 · 폴더 밖 진입 {outside}개",
        files.len()
    );
    for p in &problems {
        println!("  ✖ {p}");
    }
    if mode == AssetMode::Check {
        for rel in &changed {
            println!("  ✖ 버전 표시가 지금 내용과 맞지 않다: {rel}");
        }
        if !changed.is_empty() {
            println!("  → php scripts/community_asset_version.php 로 다시 찍고 함께 커밋한다");
        }
        return if problems.is_empty() && changed.is_empty() {
            EXIT_OK
        } else {
            EXIT_FAIL
        };
    }

    for rel in &changed {
        println!("  ✎ {rel}");
    }
    if changed.is_empty() {
        println!("  (바뀐 파일 없음)");
    }
    if problems.is_empty() {
        EXIT_OK
    } else {
        EXIT_FAIL
    }
}

// ─── 7. changelog_md.php & release_changelog (no .env / no DB) ───────────────

#[derive(Clone, Serialize, Deserialize)]
struct ReleaseChangelogEntry {
    version: String,
    level: String,
    released_at: String,
    title: String,
    changes: Vec<String>,
}

fn is_changelog_version(v: &str) -> bool {
    let mut parts = v.split('.');
    let Some(a) = parts.next() else { return false };
    let Some(b) = parts.next() else { return false };
    let Some(c) = parts.next() else { return false };
    if parts.next().is_some() {
        return false;
    }
    !a.is_empty()
        && !b.is_empty()
        && !c.is_empty()
        && a.bytes().all(|x| x.is_ascii_digit())
        && b.bytes().all(|x| x.is_ascii_digit())
        && c.bytes().all(|x| x.is_ascii_digit())
}

fn is_changelog_released_at(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 16
        && b[4] == b'-'
        && b[7] == b'-'
        && b[10] == b' '
        && b[13] == b':'
        && b[..4].iter().all(u8::is_ascii_digit)
        && b[5..7].iter().all(u8::is_ascii_digit)
        && b[8..10].iter().all(u8::is_ascii_digit)
        && b[11..13].iter().all(u8::is_ascii_digit)
        && b[14..16].iter().all(u8::is_ascii_digit)
}

fn changelog_level_label(level: &str) -> &'static str {
    match level {
        "major" => "대규모",
        "minor" => "중규모",
        "patch" => "수정",
        _ => "",
    }
}

fn normalize_changelog_entry(item: &Value) -> Option<ReleaseChangelogEntry> {
    let obj = item.as_object()?;
    let version = obj.get("version").and_then(Value::as_str)?;
    let level = obj.get("level").and_then(Value::as_str)?;
    let released_at = obj.get("released_at").and_then(Value::as_str)?;
    let title = obj.get("title").and_then(Value::as_str)?;
    let changes_arr = obj.get("changes").and_then(Value::as_array)?;

    if !is_changelog_version(version)
        || changelog_level_label(level).is_empty()
        || !is_changelog_released_at(released_at)
        || title.is_empty()
        || changes_arr.is_empty()
    {
        return None;
    }

    let mut changes = Vec::with_capacity(changes_arr.len());
    for c in changes_arr {
        let s = c.as_str().filter(|s| !s.is_empty())?;
        changes.push(s.to_string());
    }

    Some(ReleaseChangelogEntry {
        version: version.to_string(),
        level: level.to_string(),
        released_at: released_at.to_string(),
        title: title.to_string(),
        changes,
    })
}

fn render_changelog_markdown(root: &Path) -> Result<String, String> {
    const MD_HEAD: &str = "# 변경 이력 (CHANGELOG)";
    const MD_NOTE: &str = "> 이 파일은 `CHANGELOG.json` 에서 `scripts/changelog_md.php` 가 만든다. 손으로 고치지 않는다. 번호 규칙: 앞자리 대규모 · 중간 중규모 · 끝자리 수정.";

    let path = root.join("CHANGELOG.json");
    let Ok(raw) = fs::read_to_string(&path) else {
        return Err("CHANGELOG.json 에 항목이 없습니다 — 만들 것이 없습니다.".to_string());
    };
    let Ok(Value::Array(list)) = serde_json::from_str::<Value>(&raw) else {
        return Err("CHANGELOG.json 에 항목이 없습니다 — 만들 것이 없습니다.".to_string());
    };

    let entries: Vec<ReleaseChangelogEntry> =
        list.iter().filter_map(normalize_changelog_entry).collect();
    if entries.is_empty() {
        return Err("CHANGELOG.json 에 항목이 없습니다 — 만들 것이 없습니다.".to_string());
    }

    let mut out = format!("{MD_HEAD}\n\n{MD_NOTE}\n");
    for entry in &entries {
        out.push_str(&format!(
            "\n## v{} — {} · {}\n\n**{}**\n\n",
            entry.version,
            entry.released_at,
            changelog_level_label(&entry.level),
            entry.title
        ));
        for change in &entry.changes {
            out.push_str(&format!("- {change}\n"));
        }
    }
    Ok(out)
}

fn to_php_pretty_json<T: Serialize>(value: &T) -> Result<String, String> {
    let mut buf = Vec::new();
    let fmt = serde_json::ser::PrettyFormatter::with_indent(b"    ");
    let mut ser = serde_json::Serializer::with_formatter(&mut buf, fmt);
    value
        .serialize(&mut ser)
        .map_err(|e| format!("JSON 으로 바꾸지 못했습니다: {e}"))?;
    String::from_utf8(buf).map_err(|e| format!("JSON UTF-8 오류: {e}"))
}

pub async fn cmd_changelog_md(args: &[String]) -> i32 {
    let root = detect_repo_root(option_val(args, "root"), "CHANGELOG.json");
    let md = match render_changelog_markdown(&root) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("{e}");
            return EXIT_FAIL;
        }
    };
    if has_flag(args, "write") {
        let out_path = root.join("CHANGELOG.md");
        if let Err(e) = fs::write(&out_path, md.as_bytes()) {
            eprintln!("CHANGELOG.md 를 쓰지 못했습니다({}): {e}", out_path.display());
            return EXIT_FAIL;
        }
    } else {
        print!("{md}");
    }
    EXIT_OK
}

pub async fn cmd_release_changelog(args: &[String]) -> i32 {
    let mut mode: Option<&str> = None;
    let mut explicit_root: Option<&str> = None;
    let mut version: Option<&str> = None;
    let mut level: Option<&str> = None;
    let mut released_at: Option<&str> = None;
    let mut title: Option<&str> = None;
    let mut changes: Vec<String> = Vec::new();

    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        let next_val = |idx: usize| -> Option<&str> { args.get(idx + 1).map(String::as_str) };
        match a {
            "--mode" => {
                mode = next_val(i);
                i += 2;
            }
            "--root" => {
                explicit_root = next_val(i);
                i += 2;
            }
            "--version" => {
                version = next_val(i);
                i += 2;
            }
            "--level" => {
                level = next_val(i);
                i += 2;
            }
            "--released-at" => {
                released_at = next_val(i);
                i += 2;
            }
            "--title" => {
                title = next_val(i);
                i += 2;
            }
            "--change" => {
                if let Some(c) = next_val(i) {
                    changes.push(c.to_string());
                }
                i += 2;
            }
            _ if a.starts_with("--mode=") => {
                mode = Some(&a["--mode=".len()..]);
                i += 1;
            }
            _ if a.starts_with("--root=") => {
                explicit_root = Some(&a["--root=".len()..]);
                i += 1;
            }
            _ if a.starts_with("--version=") => {
                version = Some(&a["--version=".len()..]);
                i += 1;
            }
            _ if a.starts_with("--level=") => {
                level = Some(&a["--level=".len()..]);
                i += 1;
            }
            _ if a.starts_with("--released-at=") => {
                released_at = Some(&a["--released-at=".len()..]);
                i += 1;
            }
            _ if a.starts_with("--title=") => {
                title = Some(&a["--title=".len()..]);
                i += 1;
            }
            _ if a.starts_with("--change=") => {
                changes.push(a["--change=".len()..].to_string());
                i += 1;
            }
            _ => {
                eprintln!("[사용법 오류] 알 수 없는 인자: {a}");
                return EXIT_BAD_USAGE;
            }
        }
    }

    let mode = mode.unwrap_or("print");
    if !matches!(mode, "print" | "write") {
        eprintln!("[사용법 오류] --mode 는 print 또는 write 여야 합니다");
        return EXIT_BAD_USAGE;
    }

    let (Some(ver), Some(lvl), Some(rel_at), Some(ttl)) = (version, level, released_at, title)
    else {
        eprintln!(
            "[사용법 오류] --version, --level, --released-at, --title, --change 는 필수입니다"
        );
        return EXIT_BAD_USAGE;
    };
    if changes.is_empty() {
        eprintln!("[사용법 오류] --change 를 최소 1개 이상 지정해야 합니다");
        return EXIT_BAD_USAGE;
    }

    let entry = ReleaseChangelogEntry {
        version: ver.to_string(),
        level: lvl.to_string(),
        released_at: rel_at.to_string(),
        title: ttl.to_string(),
        changes,
    };

    if mode == "print" {
        match to_php_pretty_json(&entry) {
            Ok(json) => {
                println!("{json}");
                return EXIT_OK;
            }
            Err(e) => {
                eprintln!("{e}");
                return EXIT_FAIL;
            }
        }
    }

    let root = detect_repo_root(explicit_root, "CHANGELOG.json");
    let json_path = root.join("CHANGELOG.json");
    let Ok(raw) = fs::read_to_string(&json_path) else {
        eprintln!("CHANGELOG.json 을 읽지 못했습니다");
        return EXIT_FAIL;
    };

    let json_out = match serde_json::from_str::<Vec<ReleaseChangelogEntry>>(&raw) {
        Ok(mut list) => {
            list.insert(0, entry);
            match to_php_pretty_json(&list) {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("{e}");
                    return EXIT_FAIL;
                }
            }
        }
        Err(_) => {
            let Ok(Value::Array(mut list)) = serde_json::from_str::<Value>(&raw) else {
                eprintln!("CHANGELOG.json 이 배열이 아닙니다");
                return EXIT_FAIL;
            };
            let Ok(entry_val) = serde_json::to_value(&entry) else {
                eprintln!("JSON 으로 바꾸지 못했습니다");
                return EXIT_FAIL;
            };
            list.insert(0, entry_val);
            match to_php_pretty_json(&list) {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("{e}");
                    return EXIT_FAIL;
                }
            }
        }
    };

    if fs::write(&json_path, format!("{json_out}\n").as_bytes()).is_err() {
        eprintln!("CHANGELOG.json 을 쓰지 못했습니다");
        return EXIT_FAIL;
    }

    match render_changelog_markdown(&root) {
        Ok(md) => {
            if fs::write(root.join("CHANGELOG.md"), md.as_bytes()).is_err() {
                eprintln!("CHANGELOG.md 를 쓰지 못했습니다");
                return EXIT_FAIL;
            }
        }
        Err(e) => {
            eprintln!("{e}");
            return EXIT_FAIL;
        }
    }

    EXIT_OK
}

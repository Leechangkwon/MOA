use std::collections::{HashMap, HashSet};
use std::fs::{File, OpenOptions};
use std::io::{BufRead, Read, Seek, SeekFrom, Write};
use std::net::SocketAddr;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, UNIX_EPOCH};

use chrono::{DateTime, Datelike, NaiveDateTime, TimeZone, Timelike, Utc};
use moa_core::fetch_guard::resolve_public_ip;
use moa_core::search_text::{index_text, index_text_file};
use moa_core::security::{hash_argon2id_password, is_review_account, random_hex_token};
use moa_core::totp::{is_valid_secret, totp_code, TOTP_PERIOD};
use moa_core::webpush::{
    audience_of, b64u_encode, check_endpoint, check_subscription_keys, encrypt_random,
    read_public_key_file, vapid_jwt, VAPID_SUBJECT,
};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use uuid::Uuid;

use super::{
    cli_append_line, cli_write_private, connect_pgpass, has_flag, kst_offset, load_db_and_config,
    load_env_var_raw, option_val, EXIT_BAD_USAGE, EXIT_FAIL, EXIT_MISMATCH, EXIT_OK,
};

// ─── Shared Helpers ──────────────────────────────────────────────────────────

fn now_kst_rfc3339(ts: i64) -> String {
    DateTime::<Utc>::from_timestamp(ts, 0)
        .unwrap_or_else(Utc::now)
        .with_timezone(&kst_offset())
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, false)
}

fn format_dt_kst(dt: DateTime<Utc>) -> String {
    dt.with_timezone(&kst_offset())
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, false)
}

fn parse_timestamp_str(s: &str) -> Option<i64> {
    let t = s.trim();
    if t.is_empty() {
        return None;
    }
    if let Ok(dt) = DateTime::parse_from_rfc3339(t) {
        return Some(dt.timestamp());
    }
    if let Ok(dt) = DateTime::parse_from_str(t, "%Y-%m-%d %H:%M:%S%.f%#z") {
        return Some(dt.timestamp());
    }
    if let Ok(dt) = DateTime::parse_from_str(t, "%Y-%m-%d %H:%M:%S%#z") {
        return Some(dt.timestamp());
    }
    if let Ok(ndt) = NaiveDateTime::parse_from_str(t, "%Y-%m-%d %H:%M:%S") {
        return kst_offset()
            .from_local_datetime(&ndt)
            .single()
            .map(|dt| dt.timestamp());
    }
    None
}

fn nix_geteuid_from_proc() -> Option<u32> {
    let raw = std::fs::read_to_string("/proc/self/status").ok()?;
    for line in raw.lines() {
        if let Some(rest) = line.strip_prefix("Uid:") {
            let parts: Vec<&str> = rest.split_whitespace().collect();
            if let Some(eff) = parts.get(1) {
                return eff.parse::<u32>().ok();
            }
        }
    }
    None
}

fn libc_o_nofollow() -> i32 {
    #[cfg(target_os = "linux")]
    {
        0o400000
    }
    #[cfg(not(target_os = "linux"))]
    {
        0
    }
}

fn is_al_rule_code(s: &str) -> bool {
    let Some(rest) = s.strip_prefix("AL-") else {
        return false;
    };
    (1..=2).contains(&rest.len()) && rest.bytes().all(|b| b.is_ascii_digit())
}

fn is_iso_datetime_str(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() < 20 {
        return false;
    }
    let digits_ok = b[0..4].iter().all(|c| c.is_ascii_digit())
        && b[4] == b'-'
        && b[5..7].iter().all(|c| c.is_ascii_digit())
        && b[7] == b'-'
        && b[8..10].iter().all(|c| c.is_ascii_digit())
        && b[10] == b'T'
        && b[11..13].iter().all(|c| c.is_ascii_digit())
        && b[13] == b':'
        && b[14..16].iter().all(|c| c.is_ascii_digit())
        && b[16] == b':'
        && b[17..19].iter().all(|c| c.is_ascii_digit());
    if !digits_ok {
        return false;
    }
    let tail = &b[19..];
    if tail == b"Z" {
        return true;
    }
    tail.len() == 6
        && (tail[0] == b'+' || tail[0] == b'-')
        && tail[1..3].iter().all(|c| c.is_ascii_digit())
        && tail[3] == b':'
        && tail[4..6].iter().all(|c| c.is_ascii_digit())
}

fn is_ymd_date(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 10
        && b[0..4].iter().all(|c| c.is_ascii_digit())
        && b[4] == b'-'
        && b[5..7].iter().all(|c| c.is_ascii_digit())
        && b[7] == b'-'
        && b[8..10].iter().all(|c| c.is_ascii_digit())
}

fn is_hex64(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn is_abs_clean_path(p: &str) -> bool {
    !p.is_empty()
        && p.starts_with('/')
        && !p.contains("..")
        && !p.bytes().any(|b| b < 0x20)
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        s.to_string()
    } else {
        s.chars().take(max_chars).collect()
    }
}

fn file_mtime_secs(path: &Path) -> Option<i64> {
    let meta = std::fs::metadata(path).ok()?;
    let modified = meta.modified().ok()?;
    modified
        .duration_since(UNIX_EPOCH)
        .ok()
        .map(|d| d.as_secs() as i64)
}

fn read_prefix_bytes(path: &Path, offset: u64, max_bytes: usize) -> Result<Vec<u8>, std::io::Error> {
    let mut f = File::open(path)?;
    if offset > 0 {
        f.seek(SeekFrom::Start(offset))?;
    }
    let mut buf = vec![0u8; max_bytes];
    let mut total = 0usize;
    while total < max_bytes {
        let n = f.read(&mut buf[total..])?;
        if n == 0 {
            break;
        }
        total += n;
    }
    buf.truncate(total);
    Ok(buf)
}

// ─── Shared Log Tail (`scripts/lib/log_tail.php`) ────────────────────────────

#[derive(Clone, Copy, Debug, Default)]
struct LogTailPos {
    inode: u64,
    offset: u64,
}

struct LogTailRead {
    ok: bool,
    reason: &'static str,
    lines: Vec<String>,
    inode: u64,
    offset: u64,
    advance: bool,
    path: String,
}

fn log_tail_split(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in text.split('\n') {
        let trimmed = line.strip_suffix('\r').unwrap_or(line);
        if !trimmed.is_empty() {
            out.push(trimmed.to_string());
        }
    }
    out
}

fn log_tail_end(path: &Path) -> Option<LogTailPos> {
    let meta = std::fs::metadata(path).ok()?;
    let _ = File::open(path).ok()?;
    Some(LogTailPos {
        inode: meta.ino(),
        offset: meta.len(),
    })
}

fn log_tail_read(
    path: &Path,
    prev_path: Option<&Path>,
    pos: LogTailPos,
    max_bytes: usize,
    whole_lines: bool,
) -> LogTailRead {
    let max_b = max_bytes.max(1);
    let path_str = path.display().to_string();
    let meta = match std::fs::metadata(path) {
        Ok(m) => m,
        Err(e) => {
            let reason = if e.kind() == std::io::ErrorKind::PermissionDenied {
                "permission"
            } else {
                "unreadable"
            };
            return LogTailRead {
                ok: false,
                reason,
                lines: Vec::new(),
                inode: pos.inode,
                offset: pos.offset,
                advance: false,
                path: path_str,
            };
        }
    };
    if File::open(path).is_err() {
        return LogTailRead {
            ok: false,
            reason: "permission",
            lines: Vec::new(),
            inode: pos.inode,
            offset: pos.offset,
            advance: false,
            path: path_str,
        };
    }

    let inode = meta.ino();
    let size = meta.len();
    let mut lines = Vec::new();
    let mut offset = pos.offset;

    if inode != pos.inode {
        if let Some(prev) = prev_path {
            if pos.inode != 0 && pos.offset > 0 {
                if let Ok(prev_meta) = std::fs::metadata(prev) {
                    if prev_meta.ino() == pos.inode && prev_meta.len() > pos.offset {
                        let take = ((prev_meta.len() - pos.offset) as usize).min(max_b);
                        if let Ok(bytes) = read_prefix_bytes(prev, pos.offset, take) {
                            let tail = String::from_utf8_lossy(&bytes);
                            lines.extend(log_tail_split(&tail));
                        }
                    }
                }
            }
        }
        offset = 0;
    } else if size < offset {
        offset = 0;
    }

    if size > offset {
        let take = ((size - offset) as usize).min(max_b);
        let bytes = match read_prefix_bytes(path, offset, take) {
            Ok(b) => b,
            Err(_) => {
                return LogTailRead {
                    ok: false,
                    reason: "unreadable",
                    lines: Vec::new(),
                    inode: pos.inode,
                    offset: pos.offset,
                    advance: false,
                    path: path_str,
                };
            }
        };
        let slice: &[u8] = if whole_lines {
            match bytes.iter().rposition(|&b| b == b'\n') {
                None => {
                    if bytes.len() >= max_b {
                        &bytes
                    } else {
                        &[]
                    }
                }
                Some(cut) => &bytes[..=cut],
            }
        } else {
            &bytes
        };
        let text = String::from_utf8_lossy(slice);
        lines.extend(log_tail_split(&text));
        offset += slice.len() as u64;
    }

    LogTailRead {
        ok: true,
        reason: "",
        lines,
        inode,
        offset,
        advance: true,
        path: path_str,
    }
}

// ─── Origin Classification (`src/Origin.php`) ────────────────────────────────

const ORIGIN_HUMAN: &str = "human";
const ORIGIN_SYSTEM: &str = "system";
const ORIGIN_CLAUDE_REVIEW: &str = "claude-review";
const ORIGIN_CLAUDE_SESSION: &str = "claude-session";
const ORIGIN_HINT_PARTIAL: &str = "partial";

fn is_origin_value(s: &str) -> bool {
    matches!(
        s,
        ORIGIN_HUMAN | ORIGIN_SYSTEM | ORIGIN_CLAUDE_REVIEW | ORIGIN_CLAUDE_SESSION
    )
}

fn has_review_mark(ua: Option<&str>) -> bool {
    ua.is_some_and(|u| u.starts_with("tbox-review/"))
}

fn origin_classify(
    review_account: bool,
    review_mark: bool,
) -> (&'static str, Option<&'static str>) {
    match (review_account, review_mark) {
        (true, true) => (ORIGIN_CLAUDE_REVIEW, None),
        (true, false) | (false, true) => (ORIGIN_HUMAN, Some(ORIGIN_HINT_PARTIAL)),
        (false, false) => (ORIGIN_HUMAN, None),
    }
}

fn origin_of_app_action(
    actor_name: Option<&str>,
    user_agent: Option<&str>,
) -> (&'static str, Option<&'static str>) {
    origin_classify(
        actor_name.is_some_and(is_review_account),
        has_review_mark(user_agent),
    )
}

fn origin_of_group(
    accounts: &[Option<&str>],
    all_marked: bool,
) -> (&'static str, Option<&'static str>) {
    let all_review = !accounts.is_empty()
        && accounts
            .iter()
            .all(|acc| acc.is_some_and(is_review_account));
    origin_classify(all_review, all_marked)
}

fn origin_of_fixed_rule(rule: &str) -> (&'static str, Option<&'static str>) {
    match rule {
        "AL-3" => (ORIGIN_HUMAN, None),
        "AL-6" | "AL-7" | "AL-8" | "AL-22" => (ORIGIN_SYSTEM, None),
        _ => (ORIGIN_HUMAN, None),
    }
}

fn origin_title(origin: &str, rule_text: &str) -> String {
    if origin.starts_with("claude-") {
        format!("[Claude] {rule_text}")
    } else {
        rule_text.to_string()
    }
}

fn is_scratch_database(name: &str) -> bool {
    if name.is_empty() || name.len() > 63 {
        return false;
    }
    if !name
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
    {
        return false;
    }
    if name == "comm_check" {
        return true;
    }
    if let Some(rest) = name.strip_prefix("qcheck_") {
        return !rest.is_empty();
    }
    for suffix in ["_test", "_test2", "_scratch"] {
        if let Some(prefix) = name.strip_suffix(suffix) {
            return !prefix.is_empty();
        }
    }
    false
}

fn is_pg_tool_path_allowed(raw: &str) -> bool {
    if !raw.contains('/') {
        return true;
    }
    let valid_tool = |s: &str| -> bool {
        !s.is_empty() && s.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
    };
    if let Some(rest) = raw.strip_prefix("/usr/bin/") {
        return valid_tool(rest);
    }
    if let Some(rest) = raw.strip_prefix("/bin/") {
        return valid_tool(rest);
    }
    if let Some(rest) = raw.strip_prefix("/usr/lib/postgresql/") {
        if let Some((ver, bin_rest)) = rest.split_once("/bin/") {
            return !ver.is_empty()
                && ver.bytes().all(|b| b.is_ascii_digit() || b == b'.')
                && valid_tool(bin_rest);
        }
    }
    false
}

fn has_psql_cross_boundary_word(cmd: &str) -> bool {
    const EXACT_WORDS: [&str; 17] = [
        "database",
        "role",
        "user",
        "program",
        "tablespace",
        "system",
        "server",
        "subscription",
        "publication",
        "language",
        "execute",
        "do",
        "copy",
        "pg_stat_file",
        "pg_terminate_backend",
        "pg_cancel_backend",
        "pg_reload_conf",
    ];
    const PREFIX_WORDS: [&str; 5] = ["dblink", "lo_", "pg_read_", "pg_ls_", "pg_file_"];
    let mut word = String::new();
    for ch in cmd.chars().chain(std::iter::once(' ')) {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            word.push(ch.to_ascii_lowercase());
        } else if !word.is_empty() {
            if EXACT_WORDS.contains(&word.as_str())
                || word == "pg_rotate_logfile"
                || PREFIX_WORDS.iter().any(|p| word.starts_with(p))
            {
                return true;
            }
            word.clear();
        }
    }
    false
}

fn collect_db_option(args: &[&str], long: &str, short: char) -> Vec<String> {
    let mut out = Vec::new();
    for (i, &a) in args.iter().enumerate() {
        if let Some(body) = a.strip_prefix("--") {
            let (name, val_opt) = match body.split_once('=') {
                Some((n, v)) => (n, Some(v)),
                None => (body, None),
            };
            if !name.is_empty() && long.starts_with(name) {
                let val = match val_opt {
                    Some(v) => v,
                    None => args.get(i + 1).copied().unwrap_or(""),
                };
                out.push(val.to_string());
            }
            continue;
        }
        let b = a.as_bytes();
        if b.len() < 2
            || b[0] != b'-'
            || !(b[1].is_ascii_alphanumeric() || b[1] == b'?')
        {
            continue;
        }
        if let Some(pos) = a[1..].find(short) {
            let rest = &a[1 + pos + short.len_utf8()..];
            if !rest.is_empty() {
                out.push(rest.to_string());
            } else {
                out.push(args.get(i + 1).copied().unwrap_or("").to_string());
            }
        }
    }
    out
}

fn sudo_db_targets(command: &str) -> Option<Vec<String>> {
    let tokens: Vec<&str> = command.split_whitespace().collect();
    let first = *tokens.first()?;
    let tool = first.rsplit('/').next().unwrap_or(first);
    if !matches!(
        tool,
        "psql" | "pg_dump" | "pg_restore" | "dropdb" | "createdb"
    ) {
        return None;
    }
    if !is_pg_tool_path_allowed(first) {
        return None;
    }
    let args = &tokens[1..];

    if tool == "psql" {
        if command.contains('\\') || has_psql_cross_boundary_word(command) {
            return None;
        }
        let mut has_command = false;
        for &a in args {
            if let Some(body) = a.strip_prefix("--") {
                let name = body.split('=').next().unwrap_or("");
                if !name.is_empty()
                    && ["file", "output", "log-file"]
                        .iter()
                        .any(|l| l.starts_with(name))
                {
                    return None;
                }
                if name.len() >= 3 && "command".starts_with(name) {
                    has_command = true;
                }
                continue;
            }
            if let Some(rest) = a.strip_prefix('-') {
                if !rest.contains('-') && rest.chars().any(|c| matches!(c, 'f' | 'o' | 'L')) {
                    return None;
                }
            }
            if a == "-c"
                || (a.starts_with("-c")
                    && a.len() >= 3
                    && !a.as_bytes()[2].is_ascii_whitespace())
            {
                has_command = true;
            }
        }
        if !has_command {
            return None;
        }
        let dbs = collect_db_option(args, "dbname", 'd');
        return if dbs.is_empty() { None } else { Some(dbs) };
    }

    if tool == "pg_restore" {
        for &a in args {
            if let Some(body) = a.strip_prefix("--") {
                let name = body.split('=').next().unwrap_or("");
                if name.len() >= 2 && "create".starts_with(name) {
                    return None;
                }
                continue;
            }
            let b = a.as_bytes();
            if b.len() >= 2
                && b[0] == b'-'
                && (b[1].is_ascii_alphanumeric() || b[1] == b'?')
                && a[1..].contains('C')
            {
                return None;
            }
        }
        let dbs = collect_db_option(args, "dbname", 'd');
        return if dbs.is_empty() { None } else { Some(dbs) };
    }

    const PG_DUMP_ARG_OPTS: &[&str] = &[
        "-f",
        "-F",
        "-j",
        "-n",
        "-N",
        "-t",
        "-T",
        "-Z",
        "-E",
        "-e",
        "-S",
        "-h",
        "-p",
        "-U",
        "--file",
        "--format",
        "--jobs",
        "--schema",
        "--exclude-schema",
        "--table",
        "--exclude-table",
        "--exclude-table-data",
        "--compress",
        "--encoding",
        "--extension",
        "--superuser",
        "--host",
        "--port",
        "--username",
        "--role",
        "--section",
        "--snapshot",
        "--lock-wait-timeout",
    ];
    const DROPDB_ARG_OPTS: &[&str] = &[
        "-h",
        "-p",
        "-U",
        "--host",
        "--port",
        "--username",
        "--maintenance-db",
    ];
    const CREATEDB_ARG_OPTS: &[&str] = &[
        "-D",
        "-E",
        "-l",
        "-O",
        "-S",
        "-h",
        "-p",
        "-U",
        "--tablespace",
        "--encoding",
        "--locale",
        "--owner",
        "--strategy",
        "--host",
        "--port",
        "--username",
        "--maintenance-db",
    ];

    let mut dbs = if tool == "pg_dump" {
        collect_db_option(args, "dbname", 'd')
    } else if tool == "createdb" {
        collect_db_option(args, "template", 'T')
    } else {
        Vec::new()
    };
    let arg_opts = match tool {
        "pg_dump" => PG_DUMP_ARG_OPTS,
        "dropdb" => DROPDB_ARG_OPTS,
        _ => CREATEDB_ARG_OPTS,
    };

    let mut i = 0usize;
    while i < args.len() {
        let a = args[i];
        if a.starts_with('-') {
            if arg_opts.contains(&a) {
                i += 1;
            }
            i += 1;
            continue;
        }
        dbs.push(a.to_string());
        i += 1;
    }

    let mut uniq = Vec::new();
    let mut seen = HashSet::new();
    for db in dbs {
        if seen.insert(db.clone()) {
            uniq.push(db);
        }
    }
    if uniq.is_empty() {
        None
    } else {
        Some(uniq)
    }
}

fn origin_of_sudo_command(command: &str, complete: bool) -> (&'static str, Option<&'static str>) {
    if !complete {
        return (ORIGIN_HUMAN, None);
    }
    let Some(targets) = sudo_db_targets(command) else {
        return (ORIGIN_HUMAN, None);
    };
    if targets.is_empty() {
        return (ORIGIN_HUMAN, None);
    }
    if targets.iter().all(|db| is_scratch_database(db)) {
        (ORIGIN_CLAUDE_SESSION, None)
    } else {
        (ORIGIN_HUMAN, None)
    }
}

// ─── Alerts Helpers (`scripts/lib/alerts_lib.php` & `alerts.php`) ────────────

const AL_STATE_FILE_DEFAULT: &str = "/var/lib/tbox-v2/alerts-state.json";
const AL_DEDUP_MINUTES: i64 = 30;
const AL22_DEDUP_MINUTES: i64 = 360;
const AL22_PUSH_CONF: &str = "/etc/tbox-v2/push.conf";
const AL22_PUSH_STATE_NAME: &str = "alert-push-state.json";
const AL22_STALE_MINUTES: i64 = 15;
const AL_AUTH_LOG: &str = "/var/log/auth.log";
const AL_AUTH_LOG_PREV: &str = "/var/log/auth.log.1";
const AL_SSH_SEEN_DAYS: i64 = 30;
const AL_SUDO_CMD_CHARS: usize = 200;
const AL_AUTH_LOG_MAX_BYTES: usize = 4 * 1024 * 1024;
const AL_STATE_FUTURE_SKEW_SECONDS: i64 = 300;

fn al_is_business_hours(ts: i64) -> bool {
    let dt = DateTime::<Utc>::from_timestamp(ts, 0)
        .unwrap_or_else(Utc::now)
        .with_timezone(&kst_offset());
    let dow = dt.weekday().number_from_monday();
    let hour = dt.hour();
    dow <= 5 && (9..18).contains(&hour)
}

fn al_off_hours_reason(ts: i64) -> &'static str {
    let dt = DateTime::<Utc>::from_timestamp(ts, 0)
        .unwrap_or_else(Utc::now)
        .with_timezone(&kst_offset());
    if dt.weekday().number_from_monday() >= 6 {
        "주말"
    } else {
        "업무시간 아님"
    }
}

fn al_state_time(val: &str, now: i64) -> Option<i64> {
    if val.is_empty() {
        return None;
    }
    let t = parse_timestamp_str(val)?;
    if t > now + AL_STATE_FUTURE_SKEW_SECONDS {
        return None;
    }
    Some(t)
}

fn al_scrub_secrets(cmd: &str) -> String {
    let lower = cmd.to_ascii_lowercase();
    let b = lower.as_bytes();
    let mut pass1 = String::with_capacity(cmd.len());
    let mut i = 0usize;
    while i < b.len() {
        let match_len = if lower[i..].starts_with("pgpassword=") {
            Some(11)
        } else if lower[i..].starts_with("password=") {
            Some(9)
        } else {
            None
        };
        if let Some(prefix_len) = match_len {
            let mut end = i + prefix_len;
            while end < b.len() && !b[end].is_ascii_whitespace() {
                end += 1;
            }
            if end > i + prefix_len {
                pass1.push_str("[제거됨]");
                i = end;
                continue;
            }
        }
        let ch = cmd[i..].chars().next().unwrap_or('\0');
        pass1.push(ch);
        i += ch.len_utf8();
    }

    let lower2 = pass1.to_ascii_lowercase();
    let b2 = lower2.as_bytes();
    let mut out = String::with_capacity(pass1.len());
    let mut j = 0usize;
    while j < b2.len() {
        let word_boundary_before =
            j == 0 || !(b2[j - 1].is_ascii_alphanumeric() || b2[j - 1] == b'_');
        if word_boundary_before && lower2[j..].starts_with("password") {
            let mut k = j + 8;
            if k < b2.len() && b2[k].is_ascii_whitespace() {
                while k < b2.len() && b2[k].is_ascii_whitespace() {
                    k += 1;
                }
                if k < b2.len() && (b2[k] == b'\'' || b2[k] == b'"') {
                    let quote = b2[k];
                    if let Some(rel_end) = b2[k + 1..].iter().position(|&c| c == quote) {
                        out.push_str("PASSWORD [제거됨]");
                        j = k + 1 + rel_end + 1;
                        continue;
                    }
                }
            }
        }
        let ch = pass1[j..].chars().next().unwrap_or('\0');
        out.push(ch);
        j += ch.len_utf8();
    }
    out
}

fn al_scrub_command(cmd: &str) -> String {
    truncate_chars(&al_scrub_secrets(cmd), AL_SUDO_CMD_CHARS)
}

fn al_sudo_command_key(secrets_scrubbed: &str) -> String {
    let first = secrets_scrubbed
        .trim_start()
        .split_whitespace()
        .next()
        .unwrap_or("");
    let normalized = first.replace('\\', "/");
    let raw_base = normalized.rsplit('/').next().unwrap_or("");
    let mut base: String = raw_base
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '+' | '-'))
        .collect();
    if base.len() > 32 {
        base.truncate(32);
    }
    let label = if base.is_empty() { "?" } else { &base };
    let digest = hex::encode(Sha256::digest(secrets_scrubbed.as_bytes()));
    format!("{label}#{}", &digest[..12])
}

fn al_line_time(line: &str) -> String {
    let b = line.as_bytes();
    // RFC3339 prefix: YYYY-MM-DDT[0-9:.+-]+
    if b.len() >= 20
        && b[0..4].iter().all(|c| c.is_ascii_digit())
        && b[4] == b'-'
        && b[5..7].iter().all(|c| c.is_ascii_digit())
        && b[7] == b'-'
        && b[8..10].iter().all(|c| c.is_ascii_digit())
        && b[10] == b'T'
    {
        let mut end = 11;
        while end < b.len()
            && (b[end].is_ascii_digit() || matches!(b[end], b':' | b'.' | b'+' | b'-' | b'Z'))
        {
            end += 1;
        }
        if end > 11 {
            return line[..end].to_string();
        }
    }
    // Syslog prefix: Mmm dd HH:MM:SS
    if b.len() >= 15
        && b[0].is_ascii_uppercase()
        && b[1].is_ascii_lowercase()
        && b[2].is_ascii_lowercase()
        && b[3].is_ascii_whitespace()
    {
        let rest = &line[3..];
        let trimmed = rest.trim_start();
        let spaces = rest.len() - trimmed.len();
        if spaces > 0 {
            let mut day_len = 0;
            while day_len < trimmed.len()
                && day_len < 2
                && trimmed.as_bytes()[day_len].is_ascii_digit()
            {
                day_len += 1;
            }
            if (1..=2).contains(&day_len) {
                let after_day = &trimmed[day_len..];
                let after_day_trimmed = after_day.trim_start();
                let sp2 = after_day.len() - after_day_trimmed.len();
                let tb = after_day_trimmed.as_bytes();
                if sp2 > 0
                    && tb.len() >= 8
                    && tb[0..2].iter().all(|c| c.is_ascii_digit())
                    && tb[2] == b':'
                    && tb[3..5].iter().all(|c| c.is_ascii_digit())
                    && tb[5] == b':'
                    && tb[6..8].iter().all(|c| c.is_ascii_digit())
                {
                    let total_len = 3 + spaces + day_len + sp2 + 8;
                    return line[..total_len].to_string();
                }
            }
        }
    }
    String::new()
}

fn parse_sshd_accepted(line: &str) -> Option<(&str, &str, &str)> {
    let idx = line.find("sshd[")?;
    let after_bracket = &line[idx + 5..];
    let close = after_bracket.find("]:")?;
    if close == 0 || !after_bracket[..close].bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let rest = after_bracket[close + 2..].trim_start();
    let mut parts = rest.split_whitespace();
    if parts.next()? != "Accepted" {
        return None;
    }
    let method = parts.next()?;
    if !matches!(
        method,
        "publickey" | "password" | "keyboard-interactive/pam"
    ) {
        return None;
    }
    if parts.next()? != "for" {
        return None;
    }
    let account = parts.next()?;
    if parts.next()? != "from" {
        return None;
    }
    let src_ip = parts.next()?;
    Some((method, account, src_ip))
}

fn parse_sudo_command(line: &str) -> Option<(&str, &str)> {
    let idx = line.find("sudo:")?;
    let after_sudo = line[idx + 5..].trim_start();
    let mut parts = after_sudo.splitn(2, char::is_whitespace);
    let account = parts.next()?;
    if account.is_empty() {
        return None;
    }
    let rest = parts.next()?.trim_start();
    let after_colon = rest.strip_prefix(':')?;
    let cmd_idx = after_colon.find(" COMMAND=")?;
    let command = &after_colon[cmd_idx + " COMMAND=".len()..];
    Some((account, command))
}

fn is_dangerous_sudo_command(command: &str) -> bool {
    const TOOLS: [&str; 6] = [
        "psql",
        "pg_dump",
        "pg_restore",
        "dropdb",
        "truncate",
        "chattr",
    ];
    let b = command.as_bytes();
    for tool in TOOLS {
        let mut search_from = 0;
        while let Some(pos) = command[search_from..].find(tool) {
            let abs = search_from + pos;
            let before_ok = abs == 0 || b[abs - 1] == b'/' || b[abs - 1].is_ascii_whitespace();
            let after_idx = abs + tool.len();
            let after_ok = after_idx == b.len()
                || !(b[after_idx].is_ascii_alphanumeric() || b[after_idx] == b'_');
            if before_ok && after_ok {
                return true;
            }
            search_from = abs + 1;
        }
    }
    // (^|/|\s)rm\s
    let mut search_from = 0;
    while let Some(pos) = command[search_from..].find("rm") {
        let abs = search_from + pos;
        let before_ok = abs == 0 || b[abs - 1] == b'/' || b[abs - 1].is_ascii_whitespace();
        let after_idx = abs + 2;
        let after_ok = after_idx < b.len() && b[after_idx].is_ascii_whitespace();
        if before_ok && after_ok {
            return true;
        }
        search_from = abs + 1;
    }
    // find\b.*-delete
    let mut search_from = 0;
    while let Some(pos) = command[search_from..].find("find") {
        let abs = search_from + pos;
        let after_idx = abs + 4;
        let after_ok = after_idx == b.len()
            || !(b[after_idx].is_ascii_alphanumeric() || b[after_idx] == b'_');
        if after_ok && command[after_idx..].contains("-delete") {
            return true;
        }
        search_from = abs + 1;
    }
    false
}

fn al_push_state_dir(conf_path: &Path) -> Option<String> {
    if !conf_path.is_file() {
        return None;
    }
    let bytes = read_prefix_bytes(conf_path, 0, 65536).ok()?;
    let text = String::from_utf8_lossy(&bytes);
    for line in text.lines() {
        let trimmed = line.trim_end_matches('\r');
        if let Some(val) = trimmed.strip_prefix("STATE_DIR=") {
            if (1..=255).contains(&val.len())
                && val.starts_with('/')
                && !val.contains("..")
                && val.bytes().all(|b| {
                    b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'/' | b'-')
                })
            {
                return Some(val.to_string());
            }
        }
    }
    None
}

fn append_audit_copy_nofollow(path: &Path, json_line: &str) -> Result<(), String> {
    let lmeta = std::fs::symlink_metadata(path)
        .map_err(|e| format!("감사 로그 파일 확인 실패({}): {e}", path.display()))?;
    if lmeta.file_type().is_symlink() || !lmeta.file_type().is_file() || lmeta.nlink() != 1 {
        return Err(format!("안전하지 않은 감사 로그 파일 대상: {}", path.display()));
    }
    let mut f = OpenOptions::new()
        .write(true)
        .append(true)
        .custom_flags(libc_o_nofollow())
        .open(path)
        .map_err(|e| format!("감사 로그 열기 실패({}): {e}", path.display()))?;
    let fmeta = f
        .metadata()
        .map_err(|e| format!("감사 로그 stat 실패({}): {e}", path.display()))?;
    if fmeta.dev() != lmeta.dev() || fmeta.ino() != lmeta.ino() {
        return Err(format!("감사 로그 inode 불일치: {}", path.display()));
    }
    writeln!(f, "{json_line}").map_err(|e| format!("감사 로그 쓰기 실패: {e}"))?;
    f.flush().map_err(|e| format!("감사 로그 flush 실패: {e}"))?;
    Ok(())
}

async fn cli_raise_alert(
    pool: &PgPool,
    audit_log_file: &Path,
    explicit_env: Option<&Path>,
    request_id: Uuid,
    rule: &str,
    mut evidence: Map<String, Value>,
    origin: &str,
    origin_hint: Option<&str>,
) -> Result<(), String> {
    if !is_al_rule_code(rule) {
        return Err(format!("경보 규칙 번호 형태가 아닙니다: {rule}"));
    }
    if !is_origin_value(origin) {
        return Err(format!("경보 origin 값이 아닙니다: {origin}"));
    }
    if let Some(hint) = origin_hint {
        if hint != ORIGIN_HINT_PARTIAL {
            return Err(format!("경보 origin_hint 값이 아닙니다: {hint}"));
        }
        evidence.insert(
            "origin_hint".to_string(),
            Value::String(hint.to_string()),
        );
    }

    let rule_text = evidence
        .get("rule_text")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(rule)
        .to_string();
    let title = origin_title(origin, &rule_text);
    let dispatch = match load_env_var_raw(explicit_env, "ALERT_COMMAND") {
        Some(v) if !v.is_empty() => "configured_not_sent",
        _ => "log_only",
    };

    let raised_at = now_kst_rfc3339(Utc::now().timestamp());
    let evidence_val = Value::Object(evidence.clone());
    let alert_obj = json!({
        "raised_at": raised_at,
        "rule": rule,
        "evidence": evidence_val,
        "dispatch": dispatch,
        "request_id": request_id.to_string(),
        "origin": origin,
        "title": title,
    });
    let alert_line = serde_json::to_string(&alert_obj)
        .map_err(|e| format!("경보를 직렬화할 수 없습니다: {e}"))?;

    let alerts_log_path = audit_log_file
        .parent()
        .unwrap_or_else(|| Path::new("/var/log"))
        .join("alerts.log");
    let mut alerts_log_failed = false;
    if let Err(e) = cli_append_line(&alerts_log_path, &format!("{alert_line}\n"), 0o644) {
        alerts_log_failed = true;
        eprintln!("[경고] 경보 로그에 쓰지 못했다 — 감사 행만 남긴다({rule}): {e}");
    }

    let mut detail_map = Map::new();
    detail_map.insert("route".to_string(), Value::String("cli:alerts".to_string()));
    detail_map.insert("rule".to_string(), Value::String(rule.to_string()));
    detail_map.insert("evidence".to_string(), Value::Object(evidence));
    detail_map.insert("origin".to_string(), Value::String(origin.to_string()));
    if alerts_log_failed {
        detail_map.insert("alerts_log_failed".to_string(), Value::Bool(true));
    }
    let detail_val = Value::Object(detail_map.clone());
    let summary = format!("경보 {rule} 조건이 충족되어 알림을 보냈습니다 (근거는 상세 기록)");

    sqlx::query(
        "INSERT INTO audit_logs \
         (request_id, actor_id, actor_name, actor_role, action, target_type, target_id, \
          target_name, access_level, result, reason, ip, user_agent, detail, summary) \
         VALUES ($1, NULL, NULL, NULL, 'alert.raised', 'system', NULL, $2, NULL, 'allow', NULL, NULL, NULL, $3, $4)",
    )
    .bind(request_id)
    .bind(rule)
    .bind(&detail_val)
    .bind(&summary)
    .execute(pool)
    .await
    .map_err(|e| format!("감사 로그 DB 쓰기 실패({rule}): {e}"))?;

    let audit_line_obj = json!({
        "happened_at": now_kst_rfc3339(Utc::now().timestamp()),
        "request_id": request_id.to_string(),
        "actor_id": Value::Null,
        "actor_name": Value::Null,
        "actor_role": Value::Null,
        "action": "alert.raised",
        "target_type": "system",
        "target_id": Value::Null,
        "target_name": rule,
        "access_level": Value::Null,
        "result": "allow",
        "reason": Value::Null,
        "ip": Value::Null,
        "detail": detail_val,
        "summary": summary,
    });
    if let Ok(audit_line) = serde_json::to_string(&audit_line_obj) {
        if let Err(e) = append_audit_copy_nofollow(audit_log_file, &audit_line) {
            eprintln!("[경고] 감사 파일 사본에 쓰지 못했다 — DB 감사 행은 남았다(alert.raised): {e}");
        }
    }

    Ok(())
}

#[derive(sqlx::FromRow)]
struct Al1Row {
    actor_name: String,
    n: i64,
    first_at: Option<DateTime<Utc>>,
    last_at: Option<DateTime<Utc>>,
    all_marked: Option<bool>,
}

#[derive(sqlx::FromRow)]
struct Al2Row {
    src: String,
    n: i64,
    locked: i64,
    lock_events: i64,
    after_login: i64,
    actions: Option<String>,
    last_at: Option<DateTime<Utc>>,
    accounts: Option<String>,
    all_marked: Option<bool>,
}

#[derive(sqlx::FromRow)]
struct Al5Row {
    id: i64,
    actor_name: Option<String>,
    target_name: Option<String>,
    user_agent: Option<String>,
    before_level: Option<String>,
    after_level: Option<String>,
    happened_at: DateTime<Utc>,
}

#[derive(sqlx::FromRow)]
struct Al10Row {
    actor_name: String,
    refs: i64,
    ips: i64,
    all_marked: Option<bool>,
}

#[derive(sqlx::FromRow)]
struct Al12Row {
    actor_name: String,
    n: i64,
    reasons: Option<String>,
    last_at: Option<DateTime<Utc>>,
    all_marked: Option<bool>,
}

#[derive(sqlx::FromRow)]
struct Al13Row {
    actor_name: Option<String>,
    n: i64,
    cells: Option<String>,
    reason_text: Option<String>,
    last_at: Option<DateTime<Utc>>,
    all_marked: Option<bool>,
}

#[derive(sqlx::FromRow)]
struct Al18Row {
    actor_name: Option<String>,
    n: i64,
    hosts: Option<String>,
    reason_text: Option<String>,
    last_at: Option<DateTime<Utc>>,
    all_marked: Option<bool>,
}

#[derive(sqlx::FromRow)]
struct Al19Row {
    target_name: Option<String>,
    n: i64,
    signature: Option<String>,
    uploader: Option<String>,
    last_at: Option<DateTime<Utc>>,
    accounts: Option<String>,
    all_marked: Option<bool>,
}

#[derive(sqlx::FromRow)]
struct Al20Row {
    actor_name: Option<String>,
    n: i64,
    targets: Option<String>,
    token_name: Option<String>,
    token_scope: Option<String>,
    reason_text: Option<String>,
    last_at: Option<DateTime<Utc>>,
    all_marked: Option<bool>,
}

#[derive(sqlx::FromRow)]
struct Al21Row {
    target_name: Option<String>,
    n: i64,
    actor_name: Option<String>,
    entry_count: Option<String>,
    last_at: Option<DateTime<Utc>>,
    accounts: Option<String>,
    all_marked: Option<bool>,
}

#[derive(sqlx::FromRow)]
struct Al23Row {
    who: Option<String>,
    action: String,
    n: i64,
    credential_no: Option<String>,
    credential_label: Option<String>,
    device_hint: Option<String>,
    last_at: Option<DateTime<Utc>>,
    all_marked: Option<bool>,
}

#[derive(sqlx::FromRow)]
struct Al24Row {
    token_id: Option<String>,
    actor_name: Option<String>,
    n: i64,
    ips: i64,
    last_at: Option<DateTime<Utc>>,
    all_marked: Option<bool>,
}

#[derive(sqlx::FromRow)]
struct Al25Row {
    created: i64,
    trapped: i64,
    created_ips: i64,
    trapped_ips: i64,
    last_at: Option<DateTime<Utc>>,
    all_marked: Option<bool>,
}

#[derive(sqlx::FromRow)]
struct Al22SubRow {
    alive: i64,
    failing: i64,
    since: Option<DateTime<Utc>>,
}

struct AlertRaiseCtx<'a> {
    pool: &'a PgPool,
    audit_log_file: &'a Path,
    explicit_env: Option<&'a Path>,
    request_id: Uuid,
    now: i64,
    dry_run: bool,
    state: &'a mut HashMap<String, String>,
    state_changed: &'a mut bool,
    fired: &'a mut usize,
}

async fn raise_alert_rule(
    ctx: &mut AlertRaiseCtx<'_>,
    rule: &str,
    subject: &str,
    evidence: Map<String, Value>,
    origin: (&'static str, Option<&'static str>),
    dedup_extra: Option<&str>,
) -> Result<(), String> {
    let window_minutes = if rule == "AL-22" {
        AL22_DEDUP_MINUTES
    } else {
        AL_DEDUP_MINUTES
    };
    let origin_note = match origin.1 {
        Some(h) => format!(" origin={} hint={h}", origin.0),
        None => format!(" origin={}", origin.0),
    };
    let key = match dedup_extra {
        Some(extra) => format!("{rule}|{subject}|{extra}"),
        None => format!("{rule}|{subject}"),
    };
    if let Some(last_str) = ctx.state.get(&key) {
        if let Some(last) = parse_timestamp_str(last_str) {
            if (ctx.now - last) < window_minutes * 60 {
                let subj_display = match dedup_extra {
                    Some(extra) => format!("{subject} {extra}"),
                    None => subject.to_string(),
                };
                let window_label = if window_minutes % 60 == 0 && window_minutes >= 120 {
                    format!("{}시간", window_minutes / 60)
                } else {
                    format!("{window_minutes}분")
                };
                println!("  {rule} {subj_display} — {window_label} 안에 이미 발동해 건너뛴다");
                return Ok(());
            }
        }
    }
    if ctx.dry_run {
        let ev_json = serde_json::to_string(&Value::Object(evidence))
            .unwrap_or_else(|_| "{}".to_string());
        println!("  [dry-run] {rule} {subject} {ev_json}{origin_note}");
        return Ok(());
    }

    let mut full_evidence = Map::new();
    full_evidence.insert("subject".to_string(), Value::String(subject.to_string()));
    for (k, v) in evidence {
        full_evidence.insert(k, v);
    }

    cli_raise_alert(
        ctx.pool,
        ctx.audit_log_file,
        ctx.explicit_env,
        ctx.request_id,
        rule,
        full_evidence,
        origin.0,
        origin.1,
    )
    .await?;

    ctx.state.insert(key, now_kst_rfc3339(ctx.now));
    *ctx.state_changed = true;
    *ctx.fired += 1;
    println!("  ★ {rule} {subject} 발동{origin_note}");
    Ok(())
}

// ─── 1. `cmd_alerts` (`scripts/alerts.php`) ──────────────────────────────────

pub async fn cmd_alerts(args: &[String]) -> i32 {
    let dry_run = has_flag(args, "dry-run");
    let only_raw = option_val(args, "rule");
    if let Some(r) = only_raw {
        if !is_al_rule_code(r) {
            eprintln!("[사용법 오류] --rule 은 AL-n 형식이다");
            return EXIT_BAD_USAGE;
        }
    }
    let want = |rule: &str| -> bool { only_raw.is_none_or(|o| o == rule) };

    let auth_log_arg = option_val(args, "auth-log");
    if let Some(p) = auth_log_arg {
        let pb = Path::new(p);
        if p.is_empty() || !pb.is_file() || File::open(pb).is_err() {
            eprintln!("[사용법 오류] --auth-log 파일을 읽을 수 없다: {p}");
            return EXIT_BAD_USAGE;
        }
    }

    let state_arg = option_val(args, "state");
    if let Some(p) = state_arg {
        let pb = Path::new(p);
        if p.is_empty() || !pb.parent().is_some_and(Path::is_dir) {
            eprintln!("[사용법 오류] --state 경로의 디렉터리가 없다: {p}");
            return EXIT_BAD_USAGE;
        }
    }
    let state_file = PathBuf::from(state_arg.unwrap_or(AL_STATE_FILE_DEFAULT));
    let explicit_env = option_val(args, "env-file").map(Path::new);

    let (cfg, db) = match load_db_and_config(explicit_env).await {
        Ok(res) => res,
        Err(e) => {
            eprintln!("[실패] alerts: {e}");
            return EXIT_FAIL;
        }
    };

    let mut state: HashMap<String, String> = HashMap::new();
    let mut ssh_seen: HashMap<String, String> = HashMap::new();
    let mut auth_pos = LogTailPos::default();

    let load_now = Utc::now().timestamp();
    let mut future_drops = 0usize;

    let mut state_raw: Option<String> = None;
    if let Ok(lmeta) = std::fs::symlink_metadata(&state_file) {
        let euid = nix_geteuid_from_proc();
        if euid.is_none() {
            eprintln!(
                "[경고] posix 확장이 없어 이 배치를 돌리는 계정을 알 수 없다 — 경보 상태 파일을 믿지 않고 빈 상태로 판정한다: {}",
                state_file.display()
            );
        } else if !lmeta.file_type().is_file() {
            eprintln!(
                "[경고] 경보 상태 파일이 보통 파일이 아니다(심볼릭 링크 등) — 읽지 않고 빈 상태로 판정한다(저장도 거부된다): {}",
                state_file.display()
            );
        } else if euid != Some(lmeta.uid()) || (lmeta.mode() & 0o022) != 0 || lmeta.nlink() != 1 {
            eprintln!(
                "[경고] 경보 상태 파일의 주인·권한이 맞지 않다(주인 = 이 배치 계정 · 그룹/다른 사람 쓰기 없음 · 하드 링크 하나) — 믿지 않고 빈 상태로 판정한다: {}",
                state_file.display()
            );
        } else if let Ok(mut f) = OpenOptions::new()
            .read(true)
            .custom_flags(libc_o_nofollow())
            .open(&state_file)
        {
            if let Ok(fmeta) = f.metadata() {
                if fmeta.dev() == lmeta.dev() && fmeta.ino() == lmeta.ino() {
                    let mut buf = Vec::new();
                    let _ = std::io::Read::by_ref(&mut f).take(1_048_576).read_to_end(&mut buf);
                    if let Ok(s) = String::from_utf8(buf) {
                        state_raw = Some(s);
                    }
                } else {
                    eprintln!(
                        "[경고] 경보 상태 파일이 읽는 사이 바뀌었다 — 빈 상태로 판정한다: {}",
                        state_file.display()
                    );
                }
            }
        }
    }

    if let Some(raw) = state_raw {
        if !raw.is_empty() {
            if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&raw) {
                for (k, v) in map {
                    if k == "ssh_seen" {
                        if let Value::Object(seen_map) = v {
                            for (sk, sv) in seen_map {
                                if let Some(seen_at) = sv.as_str() {
                                    if parse_timestamp_str(seen_at).is_some()
                                        && al_state_time(seen_at, load_now).is_none()
                                    {
                                        future_drops += 1;
                                        continue;
                                    }
                                    ssh_seen.insert(sk, seen_at.to_string());
                                }
                            }
                        }
                        continue;
                    }
                    if k == "auth_log_inode" {
                        if let Some(n) = v.as_u64() {
                            auth_pos.inode = n;
                        }
                        continue;
                    }
                    if k == "auth_log_offset" {
                        if let Some(n) = v.as_u64() {
                            auth_pos.offset = n;
                        }
                        continue;
                    }
                    if let Some(sv) = v.as_str() {
                        if parse_timestamp_str(sv).is_some()
                            && al_state_time(sv, load_now).is_none()
                        {
                            future_drops += 1;
                            continue;
                        }
                        state.insert(k, sv.to_string());
                    }
                }
            }
        }
    }

    if future_drops > 0 {
        eprintln!(
            "[경고] 경보 상태 파일에 지금보다 {}초 넘게 앞선 시각 {}개 — 믿지 않고 버렸다(억제 없음으로 판정): {}",
            AL_STATE_FUTURE_SKEW_SECONDS,
            future_drops,
            state_file.display()
        );
    }

    let now = Utc::now().timestamp();
    let request_id = Uuid::new_v4();
    let review_ua_like = "tbox-review/%";
    let mut state_changed = false;
    let mut ssh_seen_changed = false;
    let mut auth_pos_changed = false;
    let mut fired = 0usize;

    println!("경보 판정 시작 ({})", now_kst_rfc3339(now));

    let mut ctx = AlertRaiseCtx {
        pool: db.pool(),
        audit_log_file: &cfg.audit_log_file,
        explicit_env,
        request_id,
        now,
        dry_run,
        state: &mut state,
        state_changed: &mut state_changed,
        fired: &mut fired,
    };

    // AL-1
    if want("AL-1") {
        let rows: Vec<Al1Row> = match sqlx::query_as(
            "SELECT actor_name, count(*) AS n, \
                    min(happened_at) AS first_at, max(happened_at) AS last_at, \
                    bool_and(COALESCE(user_agent, '') LIKE $1) AS all_marked \
               FROM audit_logs \
              WHERE result = 'deny' \
                AND actor_name IS NOT NULL \
                AND action IN ('file.download','file.delete','file.update','file.level_change','authz.route') \
                AND (access_level IN ('admin-only','team') \
                     OR reason IN ('role_not_permitted','team_mismatch')) \
                AND happened_at > now() - interval '10 minutes' \
              GROUP BY actor_name \
             HAVING count(*) >= 5",
        )
        .bind(review_ua_like)
        .fetch_all(db.pool())
        .await
        {
            Ok(r) => r,
            Err(e) => {
                eprintln!("[실패] AL-1 조회 오류: {e}");
                return EXIT_FAIL;
            }
        };
        for r in &rows {
            let mut ev = Map::new();
            ev.insert(
                "rule_text".to_string(),
                Value::String("admin-only·team 접근 거부 10분 내 5회 이상".to_string()),
            );
            ev.insert("count".to_string(), json!(r.n));
            ev.insert("window".to_string(), Value::String("10 minutes".to_string()));
            ev.insert(
                "first_at".to_string(),
                Value::String(r.first_at.map(format_dt_kst).unwrap_or_default()),
            );
            ev.insert(
                "last_at".to_string(),
                Value::String(r.last_at.map(format_dt_kst).unwrap_or_default()),
            );
            let origin = origin_of_group(
                &[Some(r.actor_name.as_str())],
                r.all_marked.unwrap_or(false),
            );
            if let Err(e) = raise_alert_rule(&mut ctx, "AL-1", &r.actor_name, ev, origin, None).await
            {
                eprintln!("[실패] {e}");
                return EXIT_FAIL;
            }
        }
        println!("AL-1 대상 {}명", rows.len());
    }

    // AL-2
    if want("AL-2") {
        let rows: Vec<Al2Row> = match sqlx::query_as(
            "SELECT host(ip) AS src, \
                    count(*) FILTER (WHERE action <> 'auth.lock') AS n, \
                    count(*) FILTER (WHERE reason = 'locked' AND action <> 'auth.lock') AS locked, \
                    count(*) FILTER (WHERE action = 'auth.lock') AS lock_events, \
                    count(*) FILTER (WHERE action NOT IN ('auth.login', 'auth.lock')) AS after_login, \
                    array_to_string(array_agg(DISTINCT action ORDER BY action), ',') AS actions, \
                    max(happened_at) AS last_at, \
                    string_agg(DISTINCT COALESCE(NULLIF(actor_name, ''), target_name, ''), chr(10)) AS accounts, \
                    bool_and(COALESCE(user_agent, '') LIKE $1) AS all_marked \
               FROM audit_logs \
              WHERE result = 'deny' AND ip IS NOT NULL \
                AND happened_at > now() - interval '10 minutes' \
                AND ( \
                         action = 'auth.login' \
                      OR (action = 'auth.mfa'             AND reason IN ('bad_code','code_reused')) \
                      OR (action = 'auth.password_change' AND reason = 'bad_credentials') \
                      OR (action = 'auth.mfa_disable'     AND reason IN ('bad_credentials','bad_code','code_reused')) \
                      OR (action = 'auth.mfa_enroll'      AND reason IN ('bad_code','code_reused')) \
                      OR (action = 'auth.reauth'          AND reason = 'bad_credentials') \
                      OR (action = 'auth.reauth'          AND reason IN ('passkey_invalid','passkey_challenge','passkey_counter')) \
                      OR (action = 'auth.passkey_register' AND reason IN ('bad_credentials','bad_code','code_reused')) \
                      OR (action = 'auth.lock'            AND reason = 'failed_limit') \
                    ) \
              GROUP BY host(ip) \
             HAVING count(*) FILTER (WHERE action <> 'auth.lock') >= 20 \
                 OR count(*) FILTER (WHERE reason = 'locked' AND action <> 'auth.lock') > 0 \
                 OR count(*) FILTER (WHERE action = 'auth.lock') > 0",
        )
        .bind(review_ua_like)
        .fetch_all(db.pool())
        .await
        {
            Ok(r) => r,
            Err(e) => {
                eprintln!("[실패] AL-2 조회 오류: {e}");
                return EXIT_FAIL;
            }
        };
        for r in &rows {
            let from_here = r.src == "127.0.0.1" || r.src == "::1";
            let accounts_vec: Vec<&str> = match r.accounts.as_deref() {
                Some(s) => s.split('\n').collect(),
                None => vec![""],
            };
            let accounts_opt: Vec<Option<&str>> =
                accounts_vec.iter().map(|&s| Some(s)).collect();
            let origin =
                origin_of_group(&accounts_opt, from_here && r.all_marked.unwrap_or(false));
            let mut ev = Map::new();
            ev.insert(
                "rule_text".to_string(),
                Value::String("인증 실패(로그인·비밀번호 변경·2단계 인증·재인증) 10분 내 20회 이상 또는 계정 잠금 발생(잠긴 순간·잠긴 계정 로그인 시도)".to_string()),
            );
            ev.insert("count".to_string(), json!(r.n));
            ev.insert("locked".to_string(), json!(r.locked));
            ev.insert("lock_events".to_string(), json!(r.lock_events));
            ev.insert("after_login".to_string(), json!(r.after_login));
            ev.insert(
                "actions".to_string(),
                Value::String(r.actions.clone().unwrap_or_default()),
            );
            ev.insert("window".to_string(), Value::String("10 minutes".to_string()));
            ev.insert(
                "last_at".to_string(),
                Value::String(r.last_at.map(format_dt_kst).unwrap_or_default()),
            );
            if let Err(e) = raise_alert_rule(&mut ctx, "AL-2", &r.src, ev, origin, None).await {
                eprintln!("[실패] {e}");
                return EXIT_FAIL;
            }
        }
        println!("AL-2 대상 {}개 IP", rows.len());
    }

    // AL-5
    if want("AL-5") {
        let rows: Vec<Al5Row> = match sqlx::query_as(
            "SELECT id, actor_name, target_name, user_agent, \
                    detail->'before'->>'access_level' AS before_level, \
                    detail->'after'->>'access_level'  AS after_level, \
                    happened_at \
               FROM audit_logs \
              WHERE action = 'file.level_change' AND result = 'allow' \
                AND happened_at > now() - interval '10 minutes' \
                AND CASE detail->'before'->>'access_level' \
                         WHEN 'public' THEN 1 WHEN 'internal' THEN 2 \
                         WHEN 'team' THEN 3 WHEN 'admin-only' THEN 4 ELSE 0 END \
                  > CASE detail->'after'->>'access_level' \
                         WHEN 'public' THEN 1 WHEN 'internal' THEN 2 \
                         WHEN 'team' THEN 3 WHEN 'admin-only' THEN 4 ELSE 0 END",
        )
        .fetch_all(db.pool())
        .await
        {
            Ok(r) => r,
            Err(e) => {
                eprintln!("[실패] AL-5 조회 오류: {e}");
                return EXIT_FAIL;
            }
        };
        for r in &rows {
            let mut ev = Map::new();
            ev.insert(
                "rule_text".to_string(),
                Value::String("접근 등급 하향 (노출 범위 확대)".to_string()),
            );
            ev.insert(
                "actor".to_string(),
                Value::String(r.actor_name.clone().unwrap_or_default()),
            );
            ev.insert(
                "target".to_string(),
                Value::String(r.target_name.clone().unwrap_or_default()),
            );
            ev.insert(
                "before".to_string(),
                Value::String(r.before_level.clone().unwrap_or_default()),
            );
            ev.insert(
                "after".to_string(),
                Value::String(r.after_level.clone().unwrap_or_default()),
            );
            ev.insert(
                "at".to_string(),
                Value::String(format_dt_kst(r.happened_at)),
            );
            let origin =
                origin_of_app_action(r.actor_name.as_deref(), r.user_agent.as_deref());
            let subj = format!("audit_log#{}", r.id);
            if let Err(e) = raise_alert_rule(&mut ctx, "AL-5", &subj, ev, origin, None).await {
                eprintln!("[실패] {e}");
                return EXIT_FAIL;
            }
        }
        println!("AL-5 대상 {}건", rows.len());
    }

    // AL-7
    if want("AL-7") {
        let dt_kst = DateTime::<Utc>::from_timestamp(now, 0)
            .unwrap_or_else(Utc::now)
            .with_timezone(&kst_offset());
        let hour = dt_kst.hour();
        if al_is_business_hours(now) {
            let n: i64 = match sqlx::query_scalar(
                "SELECT count(*) FROM audit_logs WHERE happened_at > now() - interval '30 minutes'",
            )
            .fetch_one(db.pool())
            .await
            {
                Ok(v) => v,
                Err(e) => {
                    eprintln!("[실패] AL-7 조회 오류: {e}");
                    return EXIT_FAIL;
                }
            };
            if n == 0 {
                let mut ev = Map::new();
                ev.insert(
                    "rule_text".to_string(),
                    Value::String("업무시간(평일 09~18시)에 감사 로그 30분간 0건".to_string()),
                );
                ev.insert("window".to_string(), Value::String("30 minutes".to_string()));
                ev.insert("count".to_string(), json!(0));
                if let Err(e) = raise_alert_rule(
                    &mut ctx,
                    "AL-7",
                    "audit_logs",
                    ev,
                    origin_of_fixed_rule("AL-7"),
                    None,
                )
                .await
                {
                    eprintln!("[실패] {e}");
                    return EXIT_FAIL;
                }
            }
            println!("AL-7 최근 30분 기록 {n}건 (업무시간)");
        } else {
            let dow_short = match dt_kst.weekday() {
                chrono::Weekday::Mon => "Mon",
                chrono::Weekday::Tue => "Tue",
                chrono::Weekday::Wed => "Wed",
                chrono::Weekday::Thu => "Thu",
                chrono::Weekday::Fri => "Fri",
                chrono::Weekday::Sat => "Sat",
                chrono::Weekday::Sun => "Sun",
            };
            println!(
                "AL-7 건너뜀 ({}, 현재 {} {}시)",
                al_off_hours_reason(now),
                dow_short,
                hour
            );
        }
    }

    // AL-10
    if want("AL-10") {
        let rows: Vec<Al10Row> = match sqlx::query_as(
            "SELECT actor_name, count(DISTINCT detail->>'login_ref') AS refs, \
                    count(DISTINCT host(ip)) AS ips, \
                    bool_and(COALESCE(user_agent, '') LIKE $1) AS all_marked \
               FROM audit_logs \
              WHERE actor_name IS NOT NULL \
                AND detail->>'login_ref' IS NOT NULL \
                AND happened_at > now() - interval '1 hour' \
              GROUP BY actor_name \
             HAVING count(DISTINCT detail->>'login_ref') >= 3",
        )
        .bind(review_ua_like)
        .fetch_all(db.pool())
        .await
        {
            Ok(r) => r,
            Err(e) => {
                eprintln!("[실패] AL-10 조회 오류: {e}");
                return EXIT_FAIL;
            }
        };
        for r in &rows {
            let mut ev = Map::new();
            ev.insert(
                "rule_text".to_string(),
                Value::String("같은 계정에 서로 다른 login_ref 가 1시간 내 3개 이상".to_string()),
            );
            ev.insert("login_refs".to_string(), json!(r.refs));
            ev.insert("ips".to_string(), json!(r.ips));
            ev.insert("window".to_string(), Value::String("1 hour".to_string()));
            let origin = origin_of_group(
                &[Some(r.actor_name.as_str())],
                r.all_marked.unwrap_or(false),
            );
            if let Err(e) = raise_alert_rule(&mut ctx, "AL-10", &r.actor_name, ev, origin, None).await
            {
                eprintln!("[실패] {e}");
                return EXIT_FAIL;
            }
        }
        println!("AL-10 대상 {}명", rows.len());
    }

    // AL-12
    if want("AL-12") {
        let rows: Vec<Al12Row> = match sqlx::query_as(
            "SELECT actor_name, count(*) AS n, array_agg(DISTINCT reason)::text AS reasons, \
                    max(happened_at) AS last_at, \
                    bool_and(COALESCE(user_agent, '') LIKE $1) AS all_marked \
               FROM audit_logs \
              WHERE action = 'file.fetch' AND result = 'deny' \
                AND actor_name IS NOT NULL \
                AND reason IN ('scheme','port','host_not_allowed','private_ip','redirect') \
                AND happened_at > now() - interval '10 minutes' \
              GROUP BY actor_name \
             HAVING count(*) >= 5",
        )
        .bind(review_ua_like)
        .fetch_all(db.pool())
        .await
        {
            Ok(r) => r,
            Err(e) => {
                eprintln!("[실패] AL-12 조회 오류: {e}");
                return EXIT_FAIL;
            }
        };
        for r in &rows {
            let mut ev = Map::new();
            ev.insert(
                "rule_text".to_string(),
                Value::String("SSRF 탐색 의심 — file.fetch 거부 10분 내 5회 이상".to_string()),
            );
            ev.insert("count".to_string(), json!(r.n));
            ev.insert(
                "reasons".to_string(),
                Value::String(r.reasons.clone().unwrap_or_default()),
            );
            ev.insert("window".to_string(), Value::String("10 minutes".to_string()));
            ev.insert(
                "last_at".to_string(),
                Value::String(r.last_at.map(format_dt_kst).unwrap_or_default()),
            );
            let origin = origin_of_group(
                &[Some(r.actor_name.as_str())],
                r.all_marked.unwrap_or(false),
            );
            if let Err(e) = raise_alert_rule(&mut ctx, "AL-12", &r.actor_name, ev, origin, None).await
            {
                eprintln!("[실패] {e}");
                return EXIT_FAIL;
            }
        }
        println!("AL-12 대상 {}명", rows.len());
    }

    // AL-13
    if want("AL-13") {
        let rows: Vec<Al13Row> = match sqlx::query_as(
            "SELECT actor_name, count(*) AS n, \
                    array_to_string(array_agg(target_name ORDER BY id), ',') AS cells, \
                    max(detail->>'reason_text') AS reason_text, \
                    max(happened_at) AS last_at, \
                    bool_and(COALESCE(user_agent, '') LIKE $1) AS all_marked \
               FROM audit_logs \
              WHERE action = 'permission.change' AND result = 'allow' \
                AND happened_at > now() - interval '5 minutes' \
              GROUP BY actor_name",
        )
        .bind(review_ua_like)
        .fetch_all(db.pool())
        .await
        {
            Ok(r) => r,
            Err(e) => {
                eprintln!("[실패] AL-13 조회 오류: {e}");
                return EXIT_FAIL;
            }
        };
        for r in &rows {
            let subj = r.actor_name.as_deref().unwrap_or("?");
            let mut ev = Map::new();
            ev.insert(
                "rule_text".to_string(),
                Value::String("권한 매트릭스 변경 — 건수와 무관하게 즉시 알린다".to_string()),
            );
            ev.insert("count".to_string(), json!(r.n));
            ev.insert(
                "cells".to_string(),
                Value::String(r.cells.clone().unwrap_or_default()),
            );
            ev.insert(
                "reason_text".to_string(),
                Value::String(r.reason_text.clone().unwrap_or_default()),
            );
            ev.insert("window".to_string(), Value::String("5 minutes".to_string()));
            ev.insert(
                "last_at".to_string(),
                Value::String(r.last_at.map(format_dt_kst).unwrap_or_default()),
            );
            let origin = origin_of_group(
                &[r.actor_name.as_deref()],
                r.all_marked.unwrap_or(false),
            );
            if let Err(e) = raise_alert_rule(&mut ctx, "AL-13", subj, ev, origin, None).await {
                eprintln!("[실패] {e}");
                return EXIT_FAIL;
            }
        }
        println!("AL-13 대상 {}명", rows.len());
    }

    // AL-18
    if want("AL-18") {
        let rows: Vec<Al18Row> = match sqlx::query_as(
            "SELECT actor_name, count(*) AS n, \
                    array_to_string(array_agg(target_name ORDER BY id), ',') AS hosts, \
                    max(detail->>'reason_text') AS reason_text, \
                    max(happened_at) AS last_at, \
                    bool_and(COALESCE(user_agent, '') LIKE $1) AS all_marked \
               FROM audit_logs \
              WHERE action = 'fetch_host.change' AND result = 'allow' \
                AND happened_at > now() - interval '5 minutes' \
              GROUP BY actor_name",
        )
        .bind(review_ua_like)
        .fetch_all(db.pool())
        .await
        {
            Ok(r) => r,
            Err(e) => {
                eprintln!("[실패] AL-18 조회 오류: {e}");
                return EXIT_FAIL;
            }
        };
        for r in &rows {
            let subj = r.actor_name.as_deref().unwrap_or("?");
            let mut ev = Map::new();
            ev.insert(
                "rule_text".to_string(),
                Value::String("URL 가져오기 허용 사이트 변경 — 건수와 무관하게 즉시 알린다".to_string()),
            );
            ev.insert("count".to_string(), json!(r.n));
            ev.insert(
                "hosts".to_string(),
                Value::String(r.hosts.clone().unwrap_or_default()),
            );
            ev.insert(
                "reason_text".to_string(),
                Value::String(r.reason_text.clone().unwrap_or_default()),
            );
            ev.insert("window".to_string(), Value::String("5 minutes".to_string()));
            ev.insert(
                "last_at".to_string(),
                Value::String(r.last_at.map(format_dt_kst).unwrap_or_default()),
            );
            let origin = origin_of_group(
                &[r.actor_name.as_deref()],
                r.all_marked.unwrap_or(false),
            );
            if let Err(e) = raise_alert_rule(&mut ctx, "AL-18", subj, ev, origin, None).await {
                eprintln!("[실패] {e}");
                return EXIT_FAIL;
            }
        }
        println!("AL-18 대상 {}명", rows.len());
    }

    // AL-19
    if want("AL-19") {
        let rows: Vec<Al19Row> = match sqlx::query_as(
            "SELECT s.target_name, count(*) AS n, \
                    max(s.detail->>'signature')   AS signature, \
                    max(s.detail->>'uploader_id') AS uploader, \
                    max(s.happened_at)            AS last_at, \
                    string_agg(DISTINCT COALESCE(up.actor_name, ''), chr(10)) AS accounts, \
                    bool_and(COALESCE(up.user_agent, '') LIKE $1) AS all_marked \
               FROM audit_logs s \
               LEFT JOIN LATERAL ( \
                    SELECT a.actor_name, a.user_agent \
                      FROM audit_logs a \
                     WHERE a.target_type = 'file' AND a.target_id = s.target_id \
                       AND a.result = 'allow' \
                       AND a.action IN ('file.upload','file.upload_exec','file.fetch') \
                     ORDER BY a.id \
                     LIMIT 1 \
               ) up ON true \
              WHERE s.action = 'file.scan' AND s.result = 'deny' AND s.reason = 'infected' \
                AND s.happened_at > now() - interval '5 minutes' \
              GROUP BY s.target_name",
        )
        .bind(review_ua_like)
        .fetch_all(db.pool())
        .await
        {
            Ok(r) => r,
            Err(e) => {
                eprintln!("[실패] AL-19 조회 오류: {e}");
                return EXIT_FAIL;
            }
        };
        for r in &rows {
            let subj = r.target_name.as_deref().unwrap_or("?");
            let accounts_vec: Vec<&str> = match r.accounts.as_deref() {
                Some(s) => s.split('\n').collect(),
                None => vec![""],
            };
            let accounts_opt: Vec<Option<&str>> =
                accounts_vec.iter().map(|&s| Some(s)).collect();
            let origin = origin_of_group(&accounts_opt, r.all_marked.unwrap_or(false));
            let mut ev = Map::new();
            ev.insert(
                "rule_text".to_string(),
                Value::String("업로드 파일에서 악성코드가 발견돼 격리했다 — 건수와 무관하게 즉시 알린다".to_string()),
            );
            ev.insert("count".to_string(), json!(r.n));
            ev.insert(
                "file_name".to_string(),
                Value::String(r.target_name.clone().unwrap_or_default()),
            );
            ev.insert(
                "signature".to_string(),
                Value::String(r.signature.clone().unwrap_or_default()),
            );
            ev.insert(
                "uploader".to_string(),
                Value::String(r.uploader.clone().unwrap_or_default()),
            );
            ev.insert("window".to_string(), Value::String("5 minutes".to_string()));
            ev.insert(
                "last_at".to_string(),
                Value::String(r.last_at.map(format_dt_kst).unwrap_or_default()),
            );
            if let Err(e) = raise_alert_rule(&mut ctx, "AL-19", subj, ev, origin, None).await {
                eprintln!("[실패] {e}");
                return EXIT_FAIL;
            }
        }
        println!("AL-19 대상 {}건", rows.len());
    }

    // AL-20
    if want("AL-20") {
        let rows: Vec<Al20Row> = match sqlx::query_as(
            "SELECT actor_name, count(*) AS n, \
                    array_to_string(array_agg(target_name ORDER BY id), ',') AS targets, \
                    max(detail->>'token_name')  AS token_name, \
                    max(detail->>'token_scope') AS token_scope, \
                    max(detail->>'reason_text') AS reason_text, \
                    max(happened_at) AS last_at, \
                    bool_and(COALESCE(user_agent, '') LIKE $1) AS all_marked \
               FROM audit_logs \
              WHERE action = 'api_token.issue' AND result = 'allow' \
                AND happened_at > now() - interval '5 minutes' \
              GROUP BY actor_name",
        )
        .bind(review_ua_like)
        .fetch_all(db.pool())
        .await
        {
            Ok(r) => r,
            Err(e) => {
                eprintln!("[실패] AL-20 조회 오류: {e}");
                return EXIT_FAIL;
            }
        };
        for r in &rows {
            let subj = r.actor_name.as_deref().unwrap_or("?");
            let mut ev = Map::new();
            ev.insert(
                "rule_text".to_string(),
                Value::String("개인 프로그램 토큰 발급 — 건수와 무관하게 즉시 알린다".to_string()),
            );
            ev.insert("count".to_string(), json!(r.n));
            ev.insert(
                "targets".to_string(),
                Value::String(r.targets.clone().unwrap_or_default()),
            );
            ev.insert(
                "token_name".to_string(),
                Value::String(r.token_name.clone().unwrap_or_default()),
            );
            ev.insert(
                "token_scope".to_string(),
                Value::String(r.token_scope.clone().unwrap_or_default()),
            );
            ev.insert(
                "reason_text".to_string(),
                Value::String(r.reason_text.clone().unwrap_or_default()),
            );
            ev.insert("window".to_string(), Value::String("5 minutes".to_string()));
            ev.insert(
                "last_at".to_string(),
                Value::String(r.last_at.map(format_dt_kst).unwrap_or_default()),
            );
            let origin = origin_of_group(
                &[r.actor_name.as_deref()],
                r.all_marked.unwrap_or(false),
            );
            if let Err(e) = raise_alert_rule(&mut ctx, "AL-20", subj, ev, origin, None).await {
                eprintln!("[실패] {e}");
                return EXIT_FAIL;
            }
        }
        println!("AL-20 대상 {}명", rows.len());
    }

    // AL-21
    if want("AL-21") {
        let rows: Vec<Al21Row> = match sqlx::query_as(
            "SELECT target_name, count(*) AS n, \
                    max(actor_name)                      AS actor_name, \
                    max(detail->>'exec_entry_count')     AS entry_count, \
                    max(happened_at)                     AS last_at, \
                    string_agg(DISTINCT COALESCE(actor_name, ''), chr(10)) AS accounts, \
                    bool_and(COALESCE(user_agent, '') LIKE $1)     AS all_marked \
               FROM audit_logs \
              WHERE action IN ('file.upload_exec','program.publish') AND result = 'allow' \
                AND happened_at > now() - interval '5 minutes' \
              GROUP BY target_name",
        )
        .bind(review_ua_like)
        .fetch_all(db.pool())
        .await
        {
            Ok(r) => r,
            Err(e) => {
                eprintln!("[실패] AL-21 조회 오류: {e}");
                return EXIT_FAIL;
            }
        };
        for r in &rows {
            let subj = r.target_name.as_deref().unwrap_or("?");
            let accounts_vec: Vec<&str> = match r.accounts.as_deref() {
                Some(s) => s.split('\n').collect(),
                None => vec![""],
            };
            let accounts_opt: Vec<Option<&str>> =
                accounts_vec.iter().map(|&s| Some(s)).collect();
            let origin = origin_of_group(&accounts_opt, r.all_marked.unwrap_or(false));
            let mut ev = Map::new();
            ev.insert(
                "rule_text".to_string(),
                Value::String("실행 파일이 든 압축본이 관리자 확인으로 올라왔다 — 건수와 무관하게 즉시 알린다".to_string()),
            );
            ev.insert("count".to_string(), json!(r.n));
            ev.insert(
                "file_name".to_string(),
                Value::String(r.target_name.clone().unwrap_or_default()),
            );
            ev.insert(
                "actor_name".to_string(),
                Value::String(r.actor_name.clone().unwrap_or_default()),
            );
            ev.insert(
                "exec_entry_count".to_string(),
                Value::String(r.entry_count.clone().unwrap_or_default()),
            );
            ev.insert("window".to_string(), Value::String("5 minutes".to_string()));
            ev.insert(
                "last_at".to_string(),
                Value::String(r.last_at.map(format_dt_kst).unwrap_or_default()),
            );
            if let Err(e) = raise_alert_rule(&mut ctx, "AL-21", subj, ev, origin, None).await {
                eprintln!("[실패] {e}");
                return EXIT_FAIL;
            }
        }
        println!("AL-21 대상 {}건", rows.len());
    }

    // AL-23
    if want("AL-23") {
        let rows: Vec<Al23Row> = match sqlx::query_as(
            "SELECT CASE WHEN action = 'auth.passkey_register' THEN COALESCE(actor_name, target_name) ELSE target_name END AS who, \
                    action, count(*) AS n, \
                    max(detail->>'credential_no')    AS credential_no, \
                    max(detail->>'credential_label') AS credential_label, \
                    max(detail->>'device_hint')      AS device_hint, \
                    max(happened_at) AS last_at, \
                    bool_and(COALESCE(user_agent, '') LIKE $1) AS all_marked \
               FROM audit_logs \
              WHERE happened_at > now() - interval '5 minutes' \
                AND ((action = 'auth.passkey_register' AND result = 'allow') \
                  OR (action = 'auth.login' AND result = 'deny' AND reason = 'passkey_counter')) \
              GROUP BY 1, action",
        )
        .bind(review_ua_like)
        .fetch_all(db.pool())
        .await
        {
            Ok(r) => r,
            Err(e) => {
                eprintln!("[실패] AL-23 조회 오류: {e}");
                return EXIT_FAIL;
            }
        };
        for r in &rows {
            let is_register = r.action == "auth.passkey_register";
            let subj = r.who.as_deref().unwrap_or("?");
            let kind = if is_register { "register" } else { "counter" };
            let mut ev = Map::new();
            ev.insert(
                "rule_text".to_string(),
                Value::String(if is_register {
                    "지문·얼굴 로그인 기기 등록 — 건수와 무관하게 즉시 알린다(새 로그인 수단)"
                        .to_string()
                } else {
                    "지문·얼굴 로그인 열쇠의 서명 횟수가 뒤로 갔다 — 열쇠 복제 의심".to_string()
                }),
            );
            ev.insert("kind".to_string(), Value::String(kind.to_string()));
            ev.insert("count".to_string(), json!(r.n));
            ev.insert(
                "account".to_string(),
                Value::String(r.who.clone().unwrap_or_default()),
            );
            ev.insert(
                "device_hint".to_string(),
                Value::String(r.device_hint.clone().unwrap_or_default()),
            );
            ev.insert(
                "credential_no".to_string(),
                Value::String(r.credential_no.clone().unwrap_or_default()),
            );
            ev.insert(
                "credential_label".to_string(),
                Value::String(r.credential_label.clone().unwrap_or_default()),
            );
            ev.insert("window".to_string(), Value::String("5 minutes".to_string()));
            ev.insert(
                "last_at".to_string(),
                Value::String(r.last_at.map(format_dt_kst).unwrap_or_default()),
            );
            let origin = origin_of_group(&[r.who.as_deref()], r.all_marked.unwrap_or(false));
            if let Err(e) =
                raise_alert_rule(&mut ctx, "AL-23", subj, ev, origin, Some(kind)).await
            {
                eprintln!("[실패] {e}");
                return EXIT_FAIL;
            }
        }
        println!("AL-23 대상 {}건", rows.len());
    }

    // AL-24
    if want("AL-24") {
        let rows: Vec<Al24Row> = match sqlx::query_as(
            "SELECT a.detail->>'token_id' AS token_id, \
                    COALESCE(max(u.username), max(a.actor_name)) AS actor_name, \
                    count(*) AS n, \
                    count(DISTINCT host(a.ip)) AS ips, \
                    max(a.happened_at) AS last_at, \
                    bool_and(COALESCE(a.user_agent, '') LIKE $1) AS all_marked \
               FROM audit_logs a \
               LEFT JOIN api_tokens t ON t.id::text = a.detail->>'token_id' \
               LEFT JOIN users u      ON u.id = t.user_id \
              WHERE a.action IN ('session.link', 'auth.token') AND a.result = 'deny' AND a.reason = 'ip_mismatch' \
                AND a.detail->>'token_id' IS NOT NULL \
                AND a.happened_at > now() - interval '10 minutes' \
              GROUP BY a.detail->>'token_id' \
             HAVING count(*) >= 3",
        )
        .bind(review_ua_like)
        .fetch_all(db.pool())
        .await
        {
            Ok(r) => r,
            Err(e) => {
                eprintln!("[실패] AL-24 조회 오류: {e}");
                return EXIT_FAIL;
            }
        };
        for r in &rows {
            let subj = r.actor_name.as_deref().unwrap_or("?");
            let token_id = r.token_id.as_deref().unwrap_or("");
            let mut ev = Map::new();
            ev.insert(
                "rule_text".to_string(),
                Value::String("이 PC 로그인 전용(IP 에 묶인) 토큰이 묶인 IP 밖에서 10분 안 3회 이상 쓰였다(로그인 링크·파일·커뮤니티 창구)".to_string()),
            );
            ev.insert("token_id".to_string(), Value::String(token_id.to_string()));
            ev.insert("count".to_string(), json!(r.n));
            ev.insert("ips".to_string(), json!(r.ips));
            ev.insert("window".to_string(), Value::String("10 minutes".to_string()));
            ev.insert(
                "last_at".to_string(),
                Value::String(r.last_at.map(format_dt_kst).unwrap_or_default()),
            );
            let origin = origin_of_group(
                &[r.actor_name.as_deref()],
                r.all_marked.unwrap_or(false),
            );
            if let Err(e) =
                raise_alert_rule(&mut ctx, "AL-24", subj, ev, origin, Some(token_id)).await
            {
                eprintln!("[실패] {e}");
                return EXIT_FAIL;
            }
        }
        println!("AL-24 대상 {}건", rows.len());
    }

    // AL-25
    if want("AL-25") {
        let row: Al25Row = match sqlx::query_as(
            "SELECT count(*) FILTER (WHERE result = 'allow') AS created, \
                    count(*) FILTER (WHERE result = 'deny' AND reason = 'honeypot') AS trapped, \
                    count(DISTINCT host(ip)) FILTER (WHERE result = 'allow') AS created_ips, \
                    count(DISTINCT host(ip)) FILTER (WHERE result = 'deny' AND reason = 'honeypot') AS trapped_ips, \
                    max(happened_at) AS last_at, \
                    bool_and(COALESCE(user_agent, '') LIKE $1) AS all_marked \
               FROM audit_logs \
              WHERE action = 'invite_request.create' AND happened_at > now() - interval '1 hour'",
        )
        .bind(review_ua_like)
        .fetch_one(db.pool())
        .await
        {
            Ok(r) => r,
            Err(e) => {
                eprintln!("[실패] AL-25 조회 오류: {e}");
                return EXIT_FAIL;
            }
        };
        let al25_origin = origin_of_group(&[], row.all_marked.unwrap_or(false));
        let last_at_str = row.last_at.map(format_dt_kst).unwrap_or_default();
        if row.created >= 20 {
            let mut ev = Map::new();
            ev.insert(
                "rule_text".to_string(),
                Value::String("초대 요청이 1시간에 20건 이상 들어왔다(공개 폼 남용 의심)".to_string()),
            );
            ev.insert("count".to_string(), json!(row.created));
            ev.insert("ips".to_string(), json!(row.created_ips));
            ev.insert("window".to_string(), Value::String("1 hour".to_string()));
            ev.insert("last_at".to_string(), Value::String(last_at_str.clone()));
            if let Err(e) =
                raise_alert_rule(&mut ctx, "AL-25", "requests", ev, al25_origin, None).await
            {
                eprintln!("[실패] {e}");
                return EXIT_FAIL;
            }
        }
        if row.trapped >= 10 {
            let mut ev = Map::new();
            ev.insert(
                "rule_text".to_string(),
                Value::String("초대 요청의 미끼 칸이 1시간에 10번 이상 채워졌다(자동 입력 의심)".to_string()),
            );
            ev.insert("count".to_string(), json!(row.trapped));
            ev.insert("ips".to_string(), json!(row.trapped_ips));
            ev.insert("window".to_string(), Value::String("1 hour".to_string()));
            ev.insert("last_at".to_string(), Value::String(last_at_str));
            if let Err(e) =
                raise_alert_rule(&mut ctx, "AL-25", "honeypot", ev, al25_origin, None).await
            {
                eprintln!("[실패] {e}");
                return EXIT_FAIL;
            }
        }
        println!("AL-25 초대 요청 1시간 {}건 · 미끼 {}건", row.created, row.trapped);
    }

    // AL-22
    if want("AL-22") {
        let mut al22_down = false;
        let push_conf_path = Path::new(AL22_PUSH_CONF);
        if let Some(push_state_dir) = al_push_state_dir(push_conf_path) {
            let push_state_path = Path::new(&push_state_dir).join(AL22_PUSH_STATE_NAME);
            let has_state = push_state_path.is_file();
            let ref_mtime = if has_state {
                file_mtime_secs(&push_state_path)
            } else {
                file_mtime_secs(push_conf_path)
            };
            let age = ref_mtime.map_or(i64::MAX, |t| (now - t).max(0));
            if age > AL22_STALE_MINUTES * 60 {
                al22_down = true;
                let mut ev = Map::new();
                ev.insert(
                    "rule_text".to_string(),
                    Value::String("휴대폰 경보를 보내는 배치가 15분 넘게 돌지 못함 — 상태 파일이 그대로".to_string()),
                );
                ev.insert(
                    "state_file".to_string(),
                    Value::String(if has_state { "unchanged" } else { "missing" }.to_string()),
                );
                ev.insert(
                    "minutes".to_string(),
                    match ref_mtime {
                        Some(_) => json!(age / 60),
                        None => Value::Null,
                    },
                );
                ev.insert(
                    "window".to_string(),
                    Value::String(format!("{AL22_STALE_MINUTES} minutes")),
                );
                if let Err(e) = raise_alert_rule(
                    &mut ctx,
                    "AL-22",
                    "stale",
                    ev,
                    origin_of_fixed_rule("AL-22"),
                    None,
                )
                .await
                {
                    eprintln!("[실패] {e}");
                    return EXIT_FAIL;
                }
            }
            println!(
                "AL-22 보내는 배치 상태 파일 — {} · {}",
                if has_state {
                    "있음"
                } else {
                    "없음(설정 파일 시각부터)"
                },
                match ref_mtime {
                    Some(_) => format!("{}분 전", age / 60),
                    None => "시각을 읽지 못함".to_string(),
                }
            );
        } else {
            println!("AL-22 보내는 배치 — 설정 전(push.conf 없음) · 확인하지 않는다");
        }

        let has_table: Option<bool> = sqlx::query_scalar(
            "SELECT to_regclass('public.alert_push_subscriptions') IS NOT NULL",
        )
        .fetch_one(db.pool())
        .await
        .ok()
        .flatten();
        let push_readable = if has_table == Some(true) {
            sqlx::query_scalar::<_, Option<bool>>(
                "SELECT has_table_privilege('public.alert_push_subscriptions', 'SELECT')",
            )
            .fetch_one(db.pool())
            .await
            .ok()
            .flatten()
                == Some(true)
        } else {
            false
        };

        if !push_readable {
            println!("AL-22 건너뜀 (휴대폰 경보 받기 표가 없거나 읽을 수 없다 — F-70 반영 전)");
        } else {
            let sub_row: Al22SubRow = match sqlx::query_as(
                "SELECT count(*) AS alive, \
                        count(*) FILTER (WHERE fail_since IS NOT NULL \
                                           AND fail_since <= now() - interval '24 hours') AS failing, \
                        min(fail_since) AS since \
                   FROM alert_push_subscriptions \
                  WHERE revoked_at IS NULL",
            )
            .fetch_one(db.pool())
            .await
            {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("[실패] AL-22 조회 오류: {e}");
                    return EXIT_FAIL;
                }
            };
            if sub_row.alive > 0 && sub_row.failing == sub_row.alive {
                al22_down = true;
                let mut ev = Map::new();
                ev.insert(
                    "rule_text".to_string(),
                    Value::String("경보를 휴대폰으로 보내는 일이 24시간 동안 실패 — 살아 있는 받기 전부".to_string()),
                );
                ev.insert("subscriptions".to_string(), json!(sub_row.alive));
                ev.insert(
                    "failing_since".to_string(),
                    Value::String(sub_row.since.map(format_dt_kst).unwrap_or_default()),
                );
                ev.insert("window".to_string(), Value::String("24 hours".to_string()));
                if let Err(e) = raise_alert_rule(
                    &mut ctx,
                    "AL-22",
                    "push",
                    ev,
                    origin_of_fixed_rule("AL-22"),
                    None,
                )
                .await
                {
                    eprintln!("[실패] {e}");
                    return EXIT_FAIL;
                }
            }
            println!(
                "AL-22 살아 있는 받기 {}개 · 24시간 넘게 실패 중 {}개",
                sub_row.alive, sub_row.failing
            );
        }

        let down_key = "AL-22|down";
        if al22_down {
            if !ctx.dry_run {
                ctx.state
                    .insert(down_key.to_string(), now_kst_rfc3339(now));
                *ctx.state_changed = true;
            }
        } else if ctx.state.contains_key(down_key) {
            let mut ev = Map::new();
            ev.insert(
                "rule_text".to_string(),
                Value::String("휴대폰 경보 전달 복구 — 보내는 배치가 다시 돌고 받기 전부가 24시간 실패 상태가 아님".to_string()),
            );
            if let Err(e) = raise_alert_rule(
                &mut ctx,
                "AL-22",
                "recovered",
                ev,
                origin_of_fixed_rule("AL-22"),
                None,
            )
            .await
            {
                eprintln!("[실패] {e}");
                return EXIT_FAIL;
            }
            if !ctx.dry_run {
                ctx.state.remove(down_key);
                *ctx.state_changed = true;
            }
        }
    }

    // AL-3 & AL-9
    if want("AL-3") || want("AL-9") {
        let read = if let Some(override_path) = auth_log_arg {
            match read_prefix_bytes(Path::new(override_path), 0, AL_AUTH_LOG_MAX_BYTES) {
                Ok(bytes) => {
                    let text = String::from_utf8_lossy(&bytes);
                    LogTailRead {
                        ok: true,
                        reason: "",
                        lines: log_tail_split(&text),
                        inode: auth_pos.inode,
                        offset: auth_pos.offset,
                        advance: false,
                        path: override_path.to_string(),
                    }
                }
                Err(_) => LogTailRead {
                    ok: false,
                    reason: "unreadable",
                    lines: Vec::new(),
                    inode: auth_pos.inode,
                    offset: auth_pos.offset,
                    advance: false,
                    path: override_path.to_string(),
                },
            }
        } else {
            log_tail_read(
                Path::new(AL_AUTH_LOG),
                Some(Path::new(AL_AUTH_LOG_PREV)),
                auth_pos,
                AL_AUTH_LOG_MAX_BYTES,
                false,
            )
        };

        if !read.ok {
            println!(
                "AL-3·AL-9 [건너뜀] {} 를 읽지 못했다 ({}) — root 로 실행해야 한다",
                read.path,
                if read.reason == "permission" {
                    "권한 없음"
                } else {
                    "읽기 실패"
                }
            );
        } else {
            let mut ssh_new = 0usize;
            let mut sudo_hit = 0usize;
            let seen_cut = now - AL_SSH_SEEN_DAYS * 24 * 3600;

            for line in &read.lines {
                if want("AL-3") {
                    if let Some((method, account, src_ip)) = parse_sshd_accepted(line) {
                        let seen_key = format!("{account}@{src_ip}");
                        let first_at = ssh_seen.get(&seen_key).and_then(|s| parse_timestamp_str(s));
                        if first_at.is_none_or(|t| t < seen_cut) {
                            ssh_new += 1;
                            let mut ev = Map::new();
                            ev.insert(
                                "rule_text".to_string(),
                                Value::String("SSH 로그인 성공 — 최근 30일 안에 본 적 없는 계정@출처".to_string()),
                            );
                            ev.insert("user".to_string(), Value::String(account.to_string()));
                            ev.insert("ip".to_string(), Value::String(src_ip.to_string()));
                            ev.insert("method".to_string(), Value::String(method.to_string()));
                            ev.insert("when".to_string(), Value::String(al_line_time(line)));
                            ev.insert(
                                "window".to_string(),
                                Value::String(format!("{AL_SSH_SEEN_DAYS} days")),
                            );
                            if let Err(e) = raise_alert_rule(
                                &mut ctx,
                                "AL-3",
                                &seen_key,
                                ev,
                                origin_of_fixed_rule("AL-3"),
                                None,
                            )
                            .await
                            {
                                eprintln!("[실패] {e}");
                                return EXIT_FAIL;
                            }
                            ssh_seen.insert(seen_key, now_kst_rfc3339(now));
                            if !dry_run && auth_log_arg.is_none() {
                                ssh_seen_changed = true;
                            }
                        }
                        continue;
                    }
                }

                if want("AL-9") {
                    if let Some((account, command)) = parse_sudo_command(line) {
                        if !is_dangerous_sudo_command(command) {
                            continue;
                        }
                        sudo_hit += 1;
                        let scrubbed = al_scrub_command(command);
                        let complete = scrubbed.chars().count() < AL_SUDO_CMD_CHARS;
                        let command_key = al_sudo_command_key(&al_scrub_secrets(command));
                        let mut ev = Map::new();
                        ev.insert(
                            "rule_text".to_string(),
                            Value::String("sudo 로 데이터·로그를 지우거나 통째로 읽는 명령 실행".to_string()),
                        );
                        ev.insert("user".to_string(), Value::String(account.to_string()));
                        ev.insert("command".to_string(), Value::String(scrubbed.clone()));
                        ev.insert("command_key".to_string(), Value::String(command_key.clone()));
                        ev.insert("when".to_string(), Value::String(al_line_time(line)));
                        let origin = origin_of_sudo_command(&scrubbed, complete);
                        if let Err(e) = raise_alert_rule(
                            &mut ctx,
                            "AL-9",
                            account,
                            ev,
                            origin,
                            Some(&command_key),
                        )
                        .await
                        {
                            eprintln!("[실패] {e}");
                            return EXIT_FAIL;
                        }
                    }
                }
            }

            if !dry_run
                && read.advance
                && (read.inode != auth_pos.inode || read.offset != auth_pos.offset)
            {
                auth_pos.inode = read.inode;
                auth_pos.offset = read.offset;
                auth_pos_changed = true;
            }

            let suffix = if !read.advance {
                " (시험 모드: 오프셋을 저장하지 않는다)"
            } else if dry_run {
                " (dry-run: 오프셋을 저장하지 않는다)"
            } else {
                ""
            };
            println!(
                "AL-3·AL-9 {} 새 줄 {}개 — 새 출처 SSH {}건, 위험한 sudo {}건{}",
                read.path,
                read.lines.len(),
                ssh_new,
                sudo_hit,
                suffix
            );
        }
    }

    if state_changed || ssh_seen_changed || auth_pos_changed {
        state.retain(|_, v| {
            parse_timestamp_str(v).is_some_and(|t| (now - t) <= 7 * 24 * 3600)
        });
        ssh_seen.retain(|_, v| {
            parse_timestamp_str(v).is_some_and(|t| (now - t) <= AL_SSH_SEEN_DAYS * 24 * 3600)
        });

        let mut payload = Map::new();
        for (k, v) in &state {
            payload.insert(k.clone(), Value::String(v.clone()));
        }
        let mut seen_obj = Map::new();
        for (k, v) in &ssh_seen {
            seen_obj.insert(k.clone(), Value::String(v.clone()));
        }
        payload.insert("ssh_seen".to_string(), Value::Object(seen_obj));
        payload.insert("auth_log_inode".to_string(), json!(auth_pos.inode));
        payload.insert("auth_log_offset".to_string(), json!(auth_pos.offset));

        match serde_json::to_string_pretty(&Value::Object(payload)) {
            Ok(json_str) => {
                if let Err(e) = cli_write_private(&state_file, &format!("{json_str}\n")) {
                    eprintln!("[실패] {e}");
                    return EXIT_FAIL;
                }
            }
            Err(e) => {
                eprintln!("[실패] 경보 상태를 직렬화할 수 없습니다: {e}");
                return EXIT_FAIL;
            }
        }
    }

    println!(
        "경보 판정 끝 — 이번에 발동 {}건{}",
        fired,
        if dry_run { " (dry-run)" } else { "" }
    );
    EXIT_OK
}

// ─── 2. `cmd_alert_push` (`scripts/alert_push.php` + `push_bootstrap.php`) ──

const PUSH_CONF_DEFAULT: &str = "/etc/tbox-v2/push.conf";
const PUSH_ERROR_LOG_DEFAULT: &str = "/var/log/tbox-push/error.log";
const PUSH_STATE_NAME: &str = "alert-push-state.json";
const PUSH_LOCK_NAME: &str = "alert-push.lock";
const PUSH_HOURLY_CAP: i64 = 10;
const PUSH_DIGEST_HOUR: u32 = 18;
const PUSH_MAX_TRIES: i64 = 3;
const PUSH_RETRY_SECONDS: i64 = 50;
const PUSH_TTL_NOW: &str = "3600";
const PUSH_TTL_DIGEST: &str = "86400";
const PUSH_READ_MAX_BYTES: usize = 1_048_576;
const PUSH_MAX_PENDING: usize = 300;
const PUSH_OUTBOX_BATCH: i64 = 20;
const PUSH_MAX_BODY: usize = 4096;
const PUSH_MAX_RESPONSE: usize = 8192;
const PUSH_MAX_RETRY_AFTER: i64 = 3600;
const PUSH_JWT_LIFETIME: i64 = 43200;
const PUSH_MAX_PAYLOAD_BYTES: usize = 1024;

struct PushConf {
    error_log: String,
    pgpass_file: String,
    vapid_private_key_file: String,
    vapid_public_key_file: String,
    state_dir: String,
    audit_log_file: String,
    alerts_log: String,
    db_user: String,
    digest_rules: Vec<String>,
}

fn push_warn(line: &str, error_log: &str, request_id: Uuid, dry_run: bool) {
    eprintln!("{line}");
    if !dry_run {
        if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(error_log) {
            let _ = writeln!(f, "[tbox-push] request_id={request_id} {line}");
        }
    }
}

fn parse_push_conf_env(raw: &str) -> HashMap<String, String> {
    let mut vars = HashMap::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let Some((k, v)) = trimmed.split_once('=') else {
            continue;
        };
        let key = k.trim();
        let mut key_bytes = key.bytes();
        let key_ok = key_bytes
            .next()
            .is_some_and(|b| b.is_ascii_uppercase())
            && key_bytes.all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_');
        if !key_ok {
            continue;
        }
        let mut val = v.trim();
        if val.len() >= 2 {
            let b = val.as_bytes();
            if (b[0] == b'"' && b[b.len() - 1] == b'"')
                || (b[0] == b'\'' && b[b.len() - 1] == b'\'')
            {
                val = &val[1..val.len() - 1];
            }
        }
        vars.insert(key.to_string(), val.to_string());
    }
    vars
}

fn is_pg_ident(s: &str) -> bool {
    let b = s.as_bytes();
    (1..=63).contains(&b.len())
        && (b[0].is_ascii_lowercase() || b[0] == b'_')
        && b[1..]
            .iter()
            .all(|&c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_')
}

fn push_load_conf(path: &Path, request_id: Uuid, dry_run: bool) -> Result<PushConf, ()> {
    if !path.is_file() {
        push_warn(
            "[설정 오류] 보내는 배치 설정 파일을 읽을 수 없다",
            PUSH_ERROR_LOG_DEFAULT,
            request_id,
            dry_run,
        );
        return Err(());
    }
    let raw = match std::fs::read_to_string(path) {
        Ok(s) => s,
        Err(_) => {
            push_warn(
                "[설정 오류] 보내는 배치 설정 파일을 읽을 수 없다",
                PUSH_ERROR_LOG_DEFAULT,
                request_id,
                dry_run,
            );
            return Err(());
        }
    };
    let vars = parse_push_conf_env(&raw);

    let err_log_raw = vars.get("ERROR_LOG").map(String::as_str).unwrap_or("");
    let error_log = if err_log_raw.is_empty() {
        PUSH_ERROR_LOG_DEFAULT.to_string()
    } else {
        if !is_abs_clean_path(err_log_raw) {
            push_warn(
                "[설정 오류] ERROR_LOG 는 절대 경로여야 한다",
                PUSH_ERROR_LOG_DEFAULT,
                request_id,
                dry_run,
            );
            return Err(());
        }
        err_log_raw.to_string()
    };

    let require_abs = |key: &str| -> Result<String, ()> {
        let v = vars.get(key).map(String::as_str).unwrap_or("");
        if !is_abs_clean_path(v) {
            push_warn(
                &format!("[설정 오류] {key} 는 절대 경로여야 한다"),
                &error_log,
                request_id,
                dry_run,
            );
            return Err(());
        }
        Ok(v.to_string())
    };

    let pgpass_file = require_abs("PGPASSFILE")?;
    let vapid_private_key_file = require_abs("VAPID_PRIVATE_KEY_FILE")?;
    let vapid_public_key_file = require_abs("VAPID_PUBLIC_KEY_FILE")?;
    let state_dir = require_abs("STATE_DIR")?;
    let audit_log_file = require_abs("AUDIT_LOG_FILE")?;
    let alerts_log = require_abs("ALERTS_LOG")?;

    let db_name = vars.get("DB_NAME").map(String::as_str).unwrap_or("");
    if !is_pg_ident(db_name) {
        push_warn(
            "[설정 오류] DB_NAME 의 모양이 아니다",
            &error_log,
            request_id,
            dry_run,
        );
        return Err(());
    }
    let db_user = vars.get("DB_USER").map(String::as_str).unwrap_or("");
    if !is_pg_ident(db_user) {
        push_warn(
            "[설정 오류] DB_USER 의 모양이 아니다",
            &error_log,
            request_id,
            dry_run,
        );
        return Err(());
    }

    let db_host = vars.get("DB_HOST").map(String::as_str).unwrap_or("");
    let db_port = vars.get("DB_PORT").map(String::as_str).unwrap_or("");
    let host_ok = (1..=253).contains(&db_host.len())
        && db_host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b':' | b'-'));
    let port_ok = (1..=5).contains(&db_port.len())
        && db_port.bytes().all(|b| b.is_ascii_digit())
        && db_port.parse::<u16>().is_ok_and(|p| p > 0);
    if !host_ok || !port_ok {
        push_warn(
            "[설정 오류] DB_HOST·DB_PORT 의 모양이 아니다",
            &error_log,
            request_id,
            dry_run,
        );
        return Err(());
    }

    let digest_raw = vars
        .get("DIGEST_RULES")
        .map(|s| s.replace(' ', ""))
        .unwrap_or_default();
    let mut digest_rules = Vec::new();
    if !digest_raw.is_empty() {
        for part in digest_raw.split(',') {
            if !is_al_rule_code(part) {
                push_warn(
                    "[설정 오류] DIGEST_RULES 는 AL-n 을 쉼표로 이은 것이어야 한다",
                    &error_log,
                    request_id,
                    dry_run,
                );
                return Err(());
            }
            digest_rules.push(part.to_string());
        }
    }

    Ok(PushConf {
        error_log,
        pgpass_file,
        vapid_private_key_file,
        vapid_public_key_file,
        state_dir,
        audit_log_file,
        alerts_log,
        db_user: db_user.to_string(),
        digest_rules,
    })
}

fn push_rule_name(rule: &str, variant: Option<&str>) -> Option<&'static str> {
    if rule == "AL-22" && variant == Some("recovered") {
        return Some("휴대폰 경보 전달 복구");
    }
    match rule {
        "AL-1" => Some("권한 우회 시도"),
        "AL-2" => Some("로그인 무차별 대입"),
        "AL-3" => Some("새 출처 SSH 로그인"),
        "AL-5" => Some("접근 등급 하향"),
        "AL-6" => Some("정합성 불일치"),
        "AL-7" => Some("감사 로그 끊김"),
        "AL-8" => Some("백업 실패"),
        "AL-9" => Some("위험한 sudo 명령"),
        "AL-10" => Some("계정 공유 의심"),
        "AL-12" => Some("SSRF 탐색 의심"),
        "AL-13" => Some("권한 매트릭스 변경"),
        "AL-18" => Some("가져오기 허용 사이트 변경"),
        "AL-19" => Some("악성코드 발견"),
        "AL-20" => Some("개인 토큰 발급"),
        "AL-21" => Some("실행 파일이 든 압축본"),
        "AL-22" => Some("휴대폰 경보 전달 실패"),
        _ => None,
    }
}

#[derive(Clone, Debug)]
struct PushPendingItem {
    sub: i64,
    kind: String,
    rule: Option<String>,
    origin: Option<String>,
    variant: Option<String>,
    at: String,
    n: i64,
    tries: i64,
    next_at: i64,
}

#[derive(Clone, Debug)]
struct PushHourState {
    hour: String,
    sent: i64,
    overflow: i64,
}

#[derive(Clone, Debug, Default)]
struct PushDigestState {
    claude: i64,
    other: i64,
    last_date: Option<String>,
}

struct PushState {
    log: Option<LogTailPos>,
    pending: Vec<PushPendingItem>,
    hour: HashMap<String, PushHourState>,
    digest: PushDigestState,
    corrupt: bool,
}

fn clean_pending_item(obj: &Map<String, Value>) -> Option<PushPendingItem> {
    let kind = obj.get("kind")?.as_str()?;
    if !matches!(kind, "alert" | "digest" | "test" | "more") {
        return None;
    }
    let sub = obj.get("sub")?.as_i64()?;
    if sub < 1 {
        return None;
    }
    let rule = match obj.get("rule") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) if is_al_rule_code(s) => Some(s.clone()),
        _ => return None,
    };
    let origin = match obj.get("origin") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) if is_origin_value(s) => Some(s.clone()),
        _ => return None,
    };
    let variant = match obj.get("variant") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => {
            if rule.as_deref() == Some("AL-22") && s == "recovered" {
                Some(s.clone())
            } else {
                return None;
            }
        }
        _ => return None,
    };
    let at = obj.get("at")?.as_str()?;
    if !is_iso_datetime_str(at) {
        return None;
    }
    let n = obj.get("n").and_then(|v| v.as_i64()).unwrap_or(1).clamp(0, 100_000);
    let tries = obj.get("tries").and_then(|v| v.as_i64()).unwrap_or(0).max(0);
    let next_at = obj.get("next_at").and_then(|v| v.as_i64()).unwrap_or(0).max(0);
    Some(PushPendingItem {
        sub,
        kind: kind.to_string(),
        rule,
        origin,
        variant,
        at: at.to_string(),
        n,
        tries,
        next_at,
    })
}

fn push_state_load(path: &Path) -> PushState {
    let mut state = PushState {
        log: None,
        pending: Vec::new(),
        hour: HashMap::new(),
        digest: PushDigestState::default(),
        corrupt: false,
    };
    if !path.is_file() {
        return state;
    }
    let bytes = match read_prefix_bytes(path, 0, 4 * 1_048_576) {
        Ok(b) if !b.is_empty() => b,
        _ => {
            state.corrupt = true;
            return state;
        }
    };
    let Ok(Value::Object(d)) = serde_json::from_slice::<Value>(&bytes) else {
        state.corrupt = true;
        return state;
    };

    if let Some(Value::Object(log_map)) = d.get("log") {
        let inode = log_map.get("inode").and_then(|v| v.as_u64()).unwrap_or(0);
        let offset = log_map.get("offset").and_then(|v| v.as_u64()).unwrap_or(0);
        state.log = Some(LogTailPos { inode, offset });
    }
    if let Some(Value::Array(arr)) = d.get("pending") {
        for item in arr {
            if let Value::Object(obj) = item {
                if let Some(clean) = clean_pending_item(obj) {
                    state.pending.push(clean);
                }
            }
        }
    }
    if let Some(Value::Object(hour_map)) = d.get("hour") {
        for (sid, hval) in hour_map {
            let sid_ok = (1..=18).contains(&sid.len()) && sid.bytes().all(|b| b.is_ascii_digit());
            if !sid_ok {
                continue;
            }
            if let Value::Object(hobj) = hval {
                if let Some(hour_str) = hobj.get("hour").and_then(|v| v.as_str()) {
                    if hour_str.len() == 10 && hour_str.bytes().all(|b| b.is_ascii_digit()) {
                        state.hour.insert(
                            sid.clone(),
                            PushHourState {
                                hour: hour_str.to_string(),
                                sent: hobj.get("sent").and_then(|v| v.as_i64()).unwrap_or(0).max(0),
                                overflow: hobj
                                    .get("overflow")
                                    .and_then(|v| v.as_i64())
                                    .unwrap_or(0)
                                    .max(0),
                            },
                        );
                    }
                }
            }
        }
    }
    if let Some(Value::Object(dg)) = d.get("digest") {
        let last_date = dg
            .get("last_date")
            .and_then(|v| v.as_str())
            .filter(|s| is_ymd_date(s))
            .map(str::to_string);
        state.digest = PushDigestState {
            claude: dg.get("claude").and_then(|v| v.as_i64()).unwrap_or(0).max(0),
            other: dg.get("other").and_then(|v| v.as_i64()).unwrap_or(0).max(0),
            last_date,
        };
    }
    state
}

fn push_state_serialize(state: &PushState) -> Result<String, String> {
    let mut hour_obj = Map::new();
    for (sid, h) in &state.hour {
        hour_obj.insert(
            sid.clone(),
            json!({
                "hour": h.hour,
                "sent": h.sent,
                "overflow": h.overflow,
            }),
        );
    }
    let pending_arr: Vec<Value> = state
        .pending
        .iter()
        .map(|p| {
            json!({
                "sub": p.sub,
                "kind": p.kind,
                "rule": p.rule,
                "origin": p.origin,
                "variant": p.variant,
                "at": p.at,
                "n": p.n,
                "tries": p.tries,
                "next_at": p.next_at,
            })
        })
        .collect();
    let log_val = match state.log {
        Some(pos) => json!({ "inode": pos.inode, "offset": pos.offset }),
        None => Value::Null,
    };
    let obj = json!({
        "v": 1,
        "log": log_val,
        "pending": pending_arr,
        "hour": Value::Object(hour_obj),
        "digest": {
            "claude": state.digest.claude,
            "other": state.digest.other,
            "last_date": state.digest.last_date,
        }
    });
    serde_json::to_string_pretty(&obj).map_err(|e| format!("상태를 직렬화할 수 없습니다: {e}"))
}

struct PushLockGuard {
    path: PathBuf,
}

impl Drop for PushLockGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

fn acquire_push_lock(lock_path: &Path) -> Result<Option<PushLockGuard>, String> {
    for attempt in 0..2 {
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(lock_path)
        {
            Ok(mut f) => {
                let _ = writeln!(f, "{}", std::process::id());
                return Ok(Some(PushLockGuard {
                    path: lock_path.to_path_buf(),
                }));
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                if attempt == 0 {
                    if let Ok(raw) = std::fs::read_to_string(lock_path) {
                        if let Ok(pid) = raw.trim().parse::<u32>() {
                            if !Path::new(&format!("/proc/{pid}")).exists() {
                                let _ = std::fs::remove_file(lock_path);
                                continue;
                            }
                        }
                    }
                }
                return Ok(None);
            }
            Err(e) => return Err(format!("잠금 파일을 열 수 없다: {e}")),
        }
    }
    Ok(None)
}

fn push_summary(action: &str, result: &str, reason: Option<&str>, target: &str) -> String {
    match (action, result, reason) {
        ("alert.push_revoke", "allow", _) => format!(
            "배치가 휴대폰 경보 받기 하나를 해지했습니다 (푸시 서버 {target} — 사유는 상세 기록)"
        ),
        ("alert.push_send", "allow", _) => format!(
            "배치가 휴대폰 경보 알림 한 건을 푸시 서버 {target} 에 넘겼습니다 (규칙·종류·상태 코드는 상세 기록)"
        ),
        ("alert.push_send", "error", Some("http_status")) => format!(
            "배치가 휴대폰 경보 알림을 푸시 서버 {target} 에 넘기지 못했습니다 — 푸시 서버가 받지 않았습니다 (상태 코드는 상세 기록)"
        ),
        ("alert.push_send", "error", Some("fetch_failed")) => format!(
            "배치가 휴대폰 경보 알림을 푸시 서버 {target} 에 보내지 못했습니다 — 연결·TLS·시간 초과 (다음 실행에 다시)"
        ),
        ("alert.push_send", "error", Some("redirect")) => format!(
            "배치가 휴대폰 경보 알림을 보내려 했지만 푸시 서버 {target} 가 다른 주소로 넘겨서(3xx) 따라가지 않았습니다"
        ),
        ("alert.push_send", "error", Some("private_ip")) => format!(
            "배치가 휴대폰 경보 알림을 보내려 했지만 푸시 서버 {target} 의 이름이 내부망 주소로 풀려 보내지 않았습니다"
        ),
        ("alert.push_send", "error", Some("host_not_allowed")) => {
            format!("배치가 허용 목록 밖 푸시 서버로 가는 받기 {target} 에 보내지 않았습니다")
        }
        ("alert.push_send", "error", Some("bad_endpoint")) => {
            "배치가 모양이 맞지 않는 받기 주소에 휴대폰 경보 알림을 보내지 않았습니다".to_string()
        }
        ("alert.push_send", "error", Some("too_large")) => format!(
            "배치가 휴대폰 경보 알림을 보냈지만 푸시 서버 {target} 의 응답 본문이 8KB 를 넘어 끊었습니다"
        ),
        ("alert.push_send", "error", Some("bad_key")) => format!(
            "배치가 받기의 기기 키로 휴대폰 경보 알림을 암호화하지 못해 보내지 않았습니다 (푸시 서버 {target})"
        ),
        ("alert.push_send", "error", Some("no_key")) => {
            "배치가 VAPID 서명 키를 읽지 못해 휴대폰 경보 알림을 보내지 않았습니다 (키 파일·권한 확인 — 계속되면 경보 AL-22)".to_string()
        }
        ("alert.push_send", "error", Some("state_corrupt")) => {
            "배치의 상태 파일이 깨져 읽기 위치를 잃었습니다 — 경보 로그의 지금 끝부터 다시 읽습니다 (그 사이 경보는 휴대폰으로 보내지 않았습니다)".to_string()
        }
        _ => format!("휴대폰 경보 배치 기록 ({action} {result})"),
    }
}

fn push_append_audit_file(path: &Path, line: &str) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let mut f = OpenOptions::new()
        .create(true)
        .append(true)
        .custom_flags(libc_o_nofollow())
        .mode(0o640)
        .open(path)
        .map_err(|e| format!("감사 로그 파일 열기 실패: {e}"))?;
    writeln!(f, "{line}").map_err(|e| format!("감사 로그 쓰기 실패: {e}"))?;
    Ok(())
}

async fn push_audit(
    pool: &PgPool,
    conf: &PushConf,
    request_id: Uuid,
    result: &str,
    action: &str,
    reason: Option<&str>,
    target_type: &str,
    target_id: Option<i64>,
    target_name: &str,
    detail: Value,
    dry_run: bool,
) {
    let summary = push_summary(action, result, reason, target_name);
    let res = sqlx::query(
        "INSERT INTO audit_logs \
         (request_id, actor_id, actor_name, actor_role, action, target_type, target_id, \
          target_name, access_level, result, reason, ip, user_agent, detail, summary) \
         VALUES ($1, NULL, NULL, NULL, $2, $3, $4, $5, NULL, $6, $7, NULL, NULL, $8, $9)",
    )
    .bind(request_id)
    .bind(action)
    .bind(target_type)
    .bind(target_id)
    .bind(target_name)
    .bind(result)
    .bind(reason)
    .bind(&detail)
    .bind(&summary)
    .execute(pool)
    .await;

    if res.is_err() {
        push_warn(
            &format!("  ! 감사 한 줄을 남기지 못했다 ({action})"),
            &conf.error_log,
            request_id,
            dry_run,
        );
        return;
    }

    let file_line = json!({
        "happened_at": now_kst_rfc3339(Utc::now().timestamp()),
        "request_id": request_id.to_string(),
        "actor_id": Value::Null,
        "actor_name": Value::Null,
        "actor_role": Value::Null,
        "action": action,
        "target_type": target_type,
        "target_id": target_id,
        "target_name": target_name,
        "access_level": Value::Null,
        "result": result,
        "reason": reason,
        "ip": Value::Null,
        "detail": detail,
        "summary": summary,
    });
    if let Ok(line_str) = serde_json::to_string(&file_line) {
        if push_append_audit_file(Path::new(&conf.audit_log_file), &line_str).is_err() {
            push_warn(
                &format!("  ! 감사 파일 사본을 남기지 못했다 ({action})"),
                &conf.error_log,
                request_id,
                dry_run,
            );
        }
    }
}

async fn push_revoke(
    pool: &PgPool,
    conf: &PushConf,
    request_id: Uuid,
    sid: i64,
    host: &str,
    reason: &str,
    dry_run: bool,
) -> bool {
    let Ok(mut tx) = pool.begin().await else {
        push_warn(
            "  ! 받기 해지 트랜잭션을 시작하지 못했다",
            &conf.error_log,
            request_id,
            dry_run,
        );
        return false;
    };
    let updated = sqlx::query(
        "UPDATE alert_push_subscriptions SET revoked_at = now(), revoked_reason = $1 \
          WHERE id = $2 AND revoked_at IS NULL",
    )
    .bind(reason)
    .bind(sid)
    .execute(&mut *tx)
    .await;

    let done = match updated {
        Ok(r) => r.rows_affected(),
        Err(_) => {
            let _ = tx.rollback().await;
            push_warn(
                "  ! 받기 해지를 되돌렸다 — 다음 실행에 다시 판정한다",
                &conf.error_log,
                request_id,
                dry_run,
            );
            return false;
        }
    };

    if done == 1 {
        let detail = json!({
            "route": "cli:alert_push",
            "host": host,
            "revoked_reason": reason,
        });
        let summary = push_summary("alert.push_revoke", "allow", None, host);
        let audit_res = sqlx::query(
            "INSERT INTO audit_logs \
             (request_id, actor_id, actor_name, actor_role, action, target_type, target_id, \
              target_name, access_level, result, reason, ip, user_agent, detail, summary) \
             VALUES ($1, NULL, NULL, NULL, 'alert.push_revoke', 'push_subscription', $2, $3, NULL, 'allow', NULL, NULL, NULL, $4, $5)",
        )
        .bind(request_id)
        .bind(sid)
        .bind(host)
        .bind(&detail)
        .bind(&summary)
        .execute(&mut *tx)
        .await;
        if audit_res.is_err() {
            let _ = tx.rollback().await;
            push_warn(
                "  ! 받기 해지를 되돌렸다 — 감사를 남기지 못함 · 다음 실행에 다시 판정한다",
                &conf.error_log,
                request_id,
                dry_run,
            );
            return false;
        }

        let file_line = json!({
            "happened_at": now_kst_rfc3339(Utc::now().timestamp()),
            "request_id": request_id.to_string(),
            "actor_id": Value::Null,
            "actor_name": Value::Null,
            "actor_role": Value::Null,
            "action": "alert.push_revoke",
            "target_type": "push_subscription",
            "target_id": sid,
            "target_name": host,
            "access_level": Value::Null,
            "result": "allow",
            "reason": Value::Null,
            "ip": Value::Null,
            "detail": detail,
            "summary": summary,
        });
        if let Ok(line_str) = serde_json::to_string(&file_line) {
            if push_append_audit_file(Path::new(&conf.audit_log_file), &line_str).is_err() {
                let _ = tx.rollback().await;
                push_warn(
                    "  ! 받기 해지를 되돌렸다 — 감사 파일 사본을 남기지 못함",
                    &conf.error_log,
                    request_id,
                    dry_run,
                );
                return false;
            }
        }
    }

    if tx.commit().await.is_err() {
        push_warn(
            "  ! 받기 해지를 되돌렸다 — 커밋 실패",
            &conf.error_log,
            request_id,
            dry_run,
        );
        return false;
    }
    done == 1
}

fn push_build_payload(p: &PushPendingItem) -> Result<String, &'static str> {
    let name = p
        .rule
        .as_deref()
        .and_then(|r| push_rule_name(r, p.variant.as_deref()));
    let val = json!({
        "v": 1,
        "kind": p.kind,
        "rule": p.rule,
        "name": name,
        "origin": p.origin,
        "at": p.at,
        "n": p.n,
    });
    let s = serde_json::to_string(&val).map_err(|_| "crypto")?;
    if s.len() > PUSH_MAX_PAYLOAD_BYTES {
        return Err("too_large");
    }
    Ok(s)
}

fn parse_retry_after(val: &str, now: i64) -> Option<i64> {
    let v = val.trim();
    if v.is_empty() || v.len() > 64 {
        return None;
    }
    if (1..=10).contains(&v.len()) && v.bytes().all(|b| b.is_ascii_digit()) {
        let secs = v.parse::<i64>().ok()?;
        return Some(secs.min(PUSH_MAX_RETRY_AFTER));
    }
    if let Ok(ndt) = NaiveDateTime::parse_from_str(v, "%a, %d %b %Y %H:%M:%S GMT") {
        let target = ndt.and_utc().timestamp();
        return Some((target - now).clamp(0, PUSH_MAX_RETRY_AFTER));
    }
    None
}

fn openssl_spki_raw_public_from_pem(pem_bytes: &[u8]) -> Result<Vec<u8>, ()> {
    let mut child = Command::new("openssl")
        .args(["pkey", "-pubout", "-outform", "DER"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| ())?;
    if let Some(mut stdin) = child.stdin.take() {
        if stdin.write_all(pem_bytes).is_err() {
            return Err(());
        }
    }
    let out = child.wait_with_output().map_err(|_| ())?;
    if !out.status.success() {
        return Err(());
    }
    // P-256 SubjectPublicKeyInfo DER is 91 bytes: 26-byte header + 65-byte uncompressed point (0x04...)
    if out.stdout.len() != 91 || out.stdout[26] != 0x04 {
        return Err(());
    }
    Ok(out.stdout[26..].to_vec())
}

fn openssl_normalize_pkcs8_pem(pem_bytes: &[u8]) -> Result<String, ()> {
    let raw_str = std::str::from_utf8(pem_bytes).map_err(|_| ())?;
    if raw_str.contains("-----BEGIN PRIVATE KEY-----") {
        return Ok(raw_str.to_string());
    }
    let mut child = Command::new("openssl")
        .args(["pkcs8", "-topk8", "-nocrypt", "-outform", "PEM"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| ())?;
    if let Some(mut stdin) = child.stdin.take() {
        if stdin.write_all(pem_bytes).is_err() {
            return Err(());
        }
    }
    let out = child.wait_with_output().map_err(|_| ())?;
    if !out.status.success() {
        return Err(());
    }
    String::from_utf8(out.stdout).map_err(|_| ())
}

#[derive(sqlx::FromRow)]
struct PushSubDbRow {
    id: i64,
    user_id: i64,
    endpoint: String,
    host: String,
    p256dh: Vec<u8>,
    auth: Vec<u8>,
    still_admin: Option<bool>,
}

#[derive(Clone)]
struct AliveSub {
    id: i64,
    user_id: i64,
    endpoint: String,
    host: String,
    p256dh: Vec<u8>,
    auth: Vec<u8>,
}

#[derive(sqlx::FromRow)]
struct OutboxRow {
    id: i64,
    user_id: i64,
}

pub async fn cmd_alert_push(args: &[String]) -> i32 {
    let request_id = Uuid::new_v4();
    let dry_run = has_flag(args, "dry-run");

    // Strict arg check matching alert_push.php (--dry-run, --once, --conf <path>)
    let mut i = 0usize;
    while i < args.len() {
        let a = &args[i];
        if a == "--conf" {
            i += 2;
            continue;
        }
        if a.starts_with("--conf=") || a == "--dry-run" || a == "--once" {
            i += 1;
            continue;
        }
        push_warn(
            "[사용법 오류] 알 수 없는 인자 — --dry-run · --once · --conf <경로> 만",
            PUSH_ERROR_LOG_DEFAULT,
            request_id,
            dry_run,
        );
        return EXIT_BAD_USAGE;
    }

    let conf_path = Path::new(option_val(args, "conf").unwrap_or(PUSH_CONF_DEFAULT));
    let Ok(conf) = push_load_conf(conf_path, request_id, dry_run) else {
        return EXIT_BAD_USAGE;
    };

    let pgpass_path = Path::new(&conf.pgpass_file);
    if !pgpass_path.is_file() || File::open(pgpass_path).is_err() {
        push_warn(
            "[설정 오류] DB 비밀번호 파일(PGPASSFILE)을 읽을 수 없다",
            &conf.error_log,
            request_id,
            dry_run,
        );
        return EXIT_BAD_USAGE;
    }

    // Connect strictly via pgpass (never reads .env!)
    let pool = match connect_pgpass(pgpass_path, &conf.db_user).await {
        Ok(p) => p,
        Err(e) => {
            push_warn(
                &format!("[실패] DB 연결 실패: {e}"),
                &conf.error_log,
                request_id,
                dry_run,
            );
            return EXIT_FAIL;
        }
    };

    let now = Utc::now().timestamp();
    let state_file = Path::new(&conf.state_dir).join(PUSH_STATE_NAME);
    println!(
        "휴대폰 경보 배치 시작 ({}){}",
        now_kst_rfc3339(now),
        if dry_run {
            " [dry-run — 아무것도 쓰지 않는다]"
        } else {
            ""
        }
    );

    let _lock_guard = if !dry_run {
        if !Path::new(&conf.state_dir).is_dir() {
            push_warn(
                "[설정 오류] 상태 폴더(STATE_DIR)가 없다",
                &conf.error_log,
                request_id,
                dry_run,
            );
            return EXIT_BAD_USAGE;
        }
        let lock_path = Path::new(&conf.state_dir).join(PUSH_LOCK_NAME);
        match acquire_push_lock(&lock_path) {
            Ok(Some(g)) => Some(g),
            Ok(None) => {
                println!("앞 실행이 아직 도는 중 — 이번은 건너뛴다");
                return EXIT_OK;
            }
            Err(e) => {
                push_warn(&format!("[실패] {e}"), &conf.error_log, request_id, dry_run);
                return EXIT_FAIL;
            }
        }
    } else {
        None
    };

    let mut state = push_state_load(&state_file);
    let first_run = state.log.is_none();
    if state.corrupt {
        push_warn(
            "[상태 파일 깨짐] 읽기 위치를 잃었다 — alerts.log 의 지금 끝부터 다시 읽는다(그 사이 경보는 휴대폰으로 보내지 않는다)",
            &conf.error_log,
            request_id,
            dry_run,
        );
        if !dry_run {
            push_audit(
                &pool,
                &conf,
                request_id,
                "error",
                "alert.push_send",
                Some("state_corrupt"),
                "push_state",
                None,
                "push_state",
                json!({ "route": "cli:alert_push", "kind": "state" }),
                dry_run,
            )
            .await;
        }
    }

    // 1. Read alerts.log
    let mut lines = Vec::new();
    let mut new_pos = state.log.unwrap_or_default();
    let alerts_log_path = Path::new(&conf.alerts_log);
    if first_run {
        let end = log_tail_end(alerts_log_path).unwrap_or_default();
        new_pos = end;
        println!(
            "처음 켬 — alerts.log 의 지금 끝({}바이트)부터 읽는다. 옛 줄은 보내지 않는다",
            end.offset
        );
    } else {
        let prev_path = PathBuf::from(format!("{}.1", conf.alerts_log));
        let read = log_tail_read(
            alerts_log_path,
            Some(&prev_path),
            new_pos,
            PUSH_READ_MAX_BYTES,
            true,
        );
        if !read.ok {
            println!(
                "alerts.log [건너뜀] 읽지 못했다 ({})",
                if read.reason == "permission" {
                    "권한 없음"
                } else {
                    "읽기 실패"
                }
            );
        } else {
            lines = read.lines;
            new_pos = LogTailPos {
                inode: read.inode,
                offset: read.offset,
            };
        }
    }

    // 2. Classify lines
    struct ImmediateEv {
        rule: String,
        origin: String,
        variant: Option<String>,
        at: String,
    }
    let mut immediate = Vec::new();
    let mut to_digest_claude = 0i64;
    let mut to_digest_other = 0i64;
    let mut bad_lines = 0usize;

    for line in &lines {
        let Ok(Value::Object(d)) = serde_json::from_str::<Value>(line) else {
            bad_lines += 1;
            continue;
        };
        let Some(rule) = d.get("rule").and_then(|v| v.as_str()) else {
            bad_lines += 1;
            continue;
        };
        if !is_al_rule_code(rule) {
            bad_lines += 1;
            continue;
        }
        let origin = d
            .get("origin")
            .and_then(|v| v.as_str())
            .filter(|o| is_origin_value(o))
            .unwrap_or(ORIGIN_HUMAN)
            .to_string();
        let at = d
            .get("raised_at")
            .and_then(|v| v.as_str())
            .filter(|s| is_iso_datetime_str(s))
            .map(str::to_string)
            .unwrap_or_else(|| now_kst_rfc3339(now));

        if origin == ORIGIN_CLAUDE_REVIEW || origin == ORIGIN_CLAUDE_SESSION {
            to_digest_claude += 1;
            continue;
        }
        if conf.digest_rules.iter().any(|r| r == rule) {
            to_digest_other += 1;
            continue;
        }
        let subject = d
            .get("evidence")
            .and_then(|v| v.as_object())
            .and_then(|ev| ev.get("subject"))
            .and_then(|v| v.as_str());
        let variant = match (rule, subject) {
            ("AL-22", Some("recovered")) => Some("recovered".to_string()),
            _ => None,
        };
        immediate.push(ImmediateEv {
            rule: rule.to_string(),
            origin,
            variant,
            at,
        });
    }
    state.digest.claude += to_digest_claude;
    state.digest.other += to_digest_other;
    let bad_suffix = if bad_lines > 0 {
        format!(" · 읽지 못한 줄 {bad_lines}")
    } else {
        String::new()
    };
    println!(
        "새 줄 {}개 — 즉시 {} · 하루 요약 칸 +{} (Claude {} · 요약 규칙 {}){}",
        lines.len(),
        immediate.len(),
        to_digest_claude + to_digest_other,
        to_digest_claude,
        to_digest_other,
        bad_suffix
    );

    // 3. Re-verify active Admin subscriptions
    let sub_rows: Vec<PushSubDbRow> = match sqlx::query_as(
        "SELECT s.id, s.user_id, s.endpoint, s.host, s.p256dh, s.auth, \
                (u.role = 'Admin' AND u.is_active) AS still_admin \
           FROM alert_push_subscriptions s \
           JOIN users u ON u.id = s.user_id \
          WHERE s.revoked_at IS NULL \
          ORDER BY s.id",
    )
    .fetch_all(&pool)
    .await
    {
        Ok(r) => r,
        Err(e) => {
            push_warn(
                &format!("[실패] 받기 조회 실패: {e}"),
                &conf.error_log,
                request_id,
                dry_run,
            );
            return EXIT_FAIL;
        }
    };

    let mut alive: HashMap<i64, AliveSub> = HashMap::new();
    let mut alive_order: Vec<i64> = Vec::new();
    let mut not_admin: Vec<(i64, String)> = Vec::new();
    for r in sub_rows {
        if r.still_admin != Some(true) {
            not_admin.push((r.id, r.host));
            continue;
        }
        alive_order.push(r.id);
        alive.insert(
            r.id,
            AliveSub {
                id: r.id,
                user_id: r.user_id,
                endpoint: r.endpoint,
                host: r.host,
                p256dh: r.p256dh,
                auth: r.auth,
            },
        );
    }

    if !not_admin.is_empty() {
        println!(
            "받는 사람 다시 확인 — 활성 Admin 이 아닌 사람의 받기 {}개{}",
            not_admin.len(),
            if dry_run {
                " (dry-run: 해지하지 않는다)"
            } else {
                " → 해지(not_admin)"
            }
        );
        if !dry_run {
            for (sid, host) in &not_admin {
                push_revoke(&pool, &conf, request_id, *sid, host, "not_admin", dry_run).await;
            }
        }
    }

    // 4-7. Enqueue pending notifications
    let kst_dt = DateTime::<Utc>::from_timestamp(now, 0)
        .unwrap_or_else(Utc::now)
        .with_timezone(&kst_offset());
    let at_now = now_kst_rfc3339(now);
    let cur_hour = kst_dt.format("%Y%m%d%H").to_string();
    let today = kst_dt.format("%Y-%m-%d").to_string();
    let mut q_alert = 0usize;
    let mut q_digest = 0usize;
    let mut q_test = 0usize;
    let mut q_more = 0usize;
    let mut overflowed = 0usize;

    // Previous hour overflow -> "more"
    let hour_keys: Vec<String> = state.hour.keys().cloned().collect();
    for sid_key in hour_keys {
        let sid = sid_key.parse::<i64>().unwrap_or(0);
        if !alive.contains_key(&sid) {
            state.hour.remove(&sid_key);
            continue;
        }
        if let Some(h) = state.hour.get(&sid_key).cloned() {
            if h.hour != cur_hour {
                if h.overflow > 0 {
                    state.pending.push(PushPendingItem {
                        sub: sid,
                        kind: "more".to_string(),
                        rule: None,
                        origin: None,
                        variant: None,
                        at: at_now.clone(),
                        n: h.overflow,
                        tries: 0,
                        next_at: 0,
                    });
                    q_more += 1;
                }
                state.hour.remove(&sid_key);
            }
        }
    }

    // Immediate alerts
    for ev in &immediate {
        for &sid in &alive_order {
            let sid_key = sid.to_string();
            let h = state.hour.entry(sid_key).or_insert_with(|| PushHourState {
                hour: cur_hour.clone(),
                sent: 0,
                overflow: 0,
            });
            if h.hour != cur_hour {
                *h = PushHourState {
                    hour: cur_hour.clone(),
                    sent: 0,
                    overflow: 0,
                };
            }
            if h.sent < PUSH_HOURLY_CAP {
                h.sent += 1;
                state.pending.push(PushPendingItem {
                    sub: sid,
                    kind: "alert".to_string(),
                    rule: Some(ev.rule.clone()),
                    origin: Some(ev.origin.clone()),
                    variant: ev.variant.clone(),
                    at: ev.at.clone(),
                    n: 1,
                    tries: 0,
                    next_at: 0,
                });
                q_alert += 1;
            } else {
                h.overflow += 1;
                overflowed += 1;
            }
        }
    }

    // Daily digest at 18:00 KST
    if kst_dt.hour() >= PUSH_DIGEST_HOUR
        && state.digest.last_date.as_deref() != Some(today.as_str())
    {
        let total = state.digest.claude + state.digest.other;
        if total > 0 {
            let digest_origin = if state.digest.other == 0 {
                ORIGIN_CLAUDE_REVIEW
            } else {
                ORIGIN_HUMAN
            };
            for &sid in &alive_order {
                state.pending.push(PushPendingItem {
                    sub: sid,
                    kind: "digest".to_string(),
                    rule: None,
                    origin: Some(digest_origin.to_string()),
                    variant: None,
                    at: at_now.clone(),
                    n: total,
                    tries: 0,
                    next_at: 0,
                });
                q_digest += 1;
            }
        }
        println!(
            "하루 요약 차례({}시) — {}건{}",
            PUSH_DIGEST_HOUR,
            total,
            if total > 0 {
                " 보냄 예정"
            } else {
                " — 0건이라 보내지 않는다"
            }
        );
        state.digest = PushDigestState {
            claude: 0,
            other: 0,
            last_date: Some(today),
        };
    }

    // Outbox test requests
    let tests: Vec<OutboxRow> = match sqlx::query_as(
        "SELECT id, user_id FROM alert_push_outbox WHERE sent_at IS NULL ORDER BY id LIMIT $1",
    )
    .bind(PUSH_OUTBOX_BATCH)
    .fetch_all(&pool)
    .await
    {
        Ok(r) => r,
        Err(e) => {
            push_warn(
                &format!("[실패] 대기표 조회 실패: {e}"),
                &conf.error_log,
                request_id,
                dry_run,
            );
            return EXIT_FAIL;
        }
    };
    for t in &tests {
        for &sid in &alive_order {
            if alive.get(&sid).is_some_and(|s| s.user_id == t.user_id) {
                state.pending.push(PushPendingItem {
                    sub: sid,
                    kind: "test".to_string(),
                    rule: None,
                    origin: None,
                    variant: None,
                    at: at_now.clone(),
                    n: 1,
                    tries: 0,
                    next_at: 0,
                });
                q_test += 1;
            }
        }
        if !dry_run {
            let _ = sqlx::query(
                "UPDATE alert_push_outbox SET sent_at = now() WHERE id = $1 AND sent_at IS NULL",
            )
            .bind(t.id)
            .execute(&pool)
            .await;
        }
    }

    state.pending.retain(|p| alive.contains_key(&p.sub));
    let mut dropped_old = 0usize;
    if state.pending.len() > PUSH_MAX_PENDING {
        dropped_old = state.pending.len() - PUSH_MAX_PENDING;
        state.pending.drain(0..dropped_old);
    }

    let mut host_counts: HashMap<&str, usize> = HashMap::new();
    for s in alive.values() {
        *host_counts.entry(s.host.as_str()).or_insert(0) += 1;
    }
    let mut host_pairs: Vec<(&str, usize)> = host_counts.into_iter().collect();
    host_pairs.sort_by(|a, b| a.0.cmp(b.0));
    let host_text = if host_pairs.is_empty() {
        "없음".to_string()
    } else {
        host_pairs
            .into_iter()
            .map(|(h, c)| format!("{h} {c}"))
            .collect::<Vec<_>>()
            .join(" · ")
    };
    let dropped_suffix = if dropped_old > 0 {
        format!(" · 대기 상한으로 버림 {dropped_old}")
    } else {
        String::new()
    };
    println!(
        "대상 받기 {}개({}) · 이번에 올림 즉시 {} · 외 n건 {} · 하루 요약 {} · 시험 {}(요청 {}) · 시간당 상한으로 미룸 {}{}",
        alive.len(),
        host_text,
        q_alert,
        q_more,
        q_digest,
        q_test,
        tests.len(),
        overflowed,
        dropped_suffix
    );

    if dry_run {
        let mut max_plain = 0usize;
        let mut due_count = 0usize;
        for p in &state.pending {
            if p.next_at <= now {
                due_count += 1;
            }
            if let Ok(pl) = push_build_payload(p) {
                max_plain = max_plain.max(pl.len());
            }
        }
        let enc_max = if max_plain == 0 {
            0
        } else {
            max_plain + 1 + 16 + 86
        };
        println!(
            "[dry-run] 보낼 알림 {due_count}건(대기 {}) · 내용 최대 {max_plain}바이트 · 암호화 본문 최대 {enc_max}바이트 · Fetch 를 부르지 않는다 · 오프셋·상태·표를 저장하지 않는다",
            state.pending.len()
        );
        println!("휴대폰 경보 배치 끝 (dry-run)");
        return EXIT_OK;
    }

    // Save cursor & queue before sending
    state.log = Some(new_pos);
    let save_state = |st: &PushState| -> Result<(), String> {
        let json_str = push_state_serialize(st)?;
        cli_write_private(&state_file, &format!("{json_str}\n"))
    };
    if let Err(e) = save_state(&state) {
        push_warn(&format!("[실패] {e}"), &conf.error_log, request_id, dry_run);
        return EXIT_FAIL;
    }

    let due_exists = state.pending.iter().any(|p| p.next_at <= now);
    let mut sent = 0usize;
    let mut failed = 0usize;
    let mut result_counts: HashMap<String, usize> = HashMap::new();

    if due_exists {
        // Load & pair-verify VAPID key
        let mut vapid_pem_pkcs8: Option<String> = None;
        let mut vapid_pub_b64u: Option<String> = None;
        if let Ok(priv_bytes) = read_prefix_bytes(Path::new(&conf.vapid_private_key_file), 0, 8192)
        {
            if !priv_bytes.is_empty() {
                if let (Ok(derived_raw), Some(file_pub), Ok(pkcs8_pem)) = (
                    openssl_spki_raw_public_from_pem(&priv_bytes),
                    read_public_key_file(Path::new(&conf.vapid_public_key_file)),
                    openssl_normalize_pkcs8_pem(&priv_bytes),
                ) {
                    if b64u_encode(&derived_raw) == file_pub {
                        vapid_pem_pkcs8 = Some(pkcs8_pem);
                        vapid_pub_b64u = Some(file_pub);
                    }
                }
            }
        }
        if vapid_pem_pkcs8.is_none() {
            println!("VAPID 키를 읽지 못했거나 공개 키 파일과 짝이 아니다 — 이번 실행은 보내지 않는다(no_key)");
        }

        let mut jwt_cache: HashMap<String, String> = HashMap::new();
        let mut keep: Vec<PushPendingItem> = Vec::new();
        let pending_snapshot = std::mem::take(&mut state.pending);

        for mut p in pending_snapshot {
            if p.next_at > now {
                keep.push(p);
                continue;
            }
            let Some(s) = alive.get(&p.sub).cloned() else {
                continue;
            };
            let host = s.host.clone();
            let detail_of = |status: Option<u16>| -> Value {
                json!({
                    "route": "cli:alert_push",
                    "host": host,
                    "status": status,
                    "rule": p.rule,
                    "kind": p.kind,
                })
            };

            let (outcome, http_status, reason, retry_after) =
                match (&vapid_pem_pkcs8, &vapid_pub_b64u) {
                    (Some(pem), Some(pub_k)) => {
                        match send_one_webpush(&s, &p, pem, pub_k, now, &mut jwt_cache).await {
                            Ok((st, ra)) => {
                                let out = if (200..300).contains(&st) {
                                    "ok"
                                } else if st == 404 || st == 410 {
                                    "gone"
                                } else if st == 413 {
                                    "drop"
                                } else if st == 429 || st >= 500 {
                                    "retry"
                                } else {
                                    "fail"
                                };
                                let rsn = if out == "ok" {
                                    None
                                } else {
                                    Some("http_status")
                                };
                                (out, Some(st), rsn, ra)
                            }
                            Err((err_reason, err_status)) => {
                                let out = match err_reason {
                                    "no_key" | "private_ip" | "too_large" | "fetch_failed" => {
                                        "retry"
                                    }
                                    _ => "fail",
                                };
                                (out, err_status, Some(err_reason), None)
                            }
                        }
                    }
                    _ => ("retry", None, Some("no_key"), None),
                };

            let key_label = match reason {
                Some(r) => format!("{outcome}:{r}"),
                None => outcome.to_string(),
            };
            *result_counts.entry(key_label).or_insert(0) += 1;

            if outcome == "ok" {
                sent += 1;
                let _ = sqlx::query(
                    "UPDATE alert_push_subscriptions SET last_ok_at = now(), fail_count = 0, fail_since = NULL WHERE id = $1",
                )
                .bind(s.id)
                .execute(&pool)
                .await;
                push_audit(
                    &pool,
                    &conf,
                    request_id,
                    "allow",
                    "alert.push_send",
                    None,
                    "push_subscription",
                    Some(s.id),
                    &host,
                    detail_of(http_status),
                    dry_run,
                )
                .await;
                continue;
            }

            failed += 1;
            push_audit(
                &pool,
                &conf,
                request_id,
                "error",
                "alert.push_send",
                reason,
                "push_subscription",
                Some(s.id),
                &host,
                detail_of(http_status),
                dry_run,
            )
            .await;

            if outcome == "gone" {
                push_revoke(&pool, &conf, request_id, s.id, &host, "gone", dry_run).await;
                alive.remove(&s.id);
                continue;
            }
            if outcome == "drop" {
                continue;
            }
            let _ = sqlx::query(
                "UPDATE alert_push_subscriptions \
                    SET fail_count = fail_count + 1, fail_since = COALESCE(fail_since, now()) \
                  WHERE id = $1",
            )
            .bind(s.id)
            .execute(&pool)
            .await;

            if outcome == "retry" && p.tries + 1 < PUSH_MAX_TRIES {
                p.tries += 1;
                p.next_at = now + PUSH_RETRY_SECONDS.max(retry_after.unwrap_or(0));
                keep.push(p);
            }
        }

        keep.retain(|p| alive.contains_key(&p.sub));
        state.pending = keep;
        if let Err(e) = save_state(&state) {
            push_warn(&format!("[실패] {e}"), &conf.error_log, request_id, dry_run);
            return EXIT_FAIL;
        }
    }

    let mut result_pairs: Vec<(String, usize)> = result_counts.into_iter().collect();
    result_pairs.sort_by(|a, b| a.0.cmp(&b.0));
    let result_suffix = if result_pairs.is_empty() {
        String::new()
    } else {
        let joined = result_pairs
            .into_iter()
            .map(|(k, c)| format!("{k} {c}"))
            .collect::<Vec<_>>()
            .join(" · ");
        format!(" ({joined})")
    };
    println!(
        "보냄 {} · 실패 {}{} · 남은 대기 {}",
        sent,
        failed,
        result_suffix,
        state.pending.len()
    );
    println!("휴대폰 경보 배치 끝");
    EXIT_OK
}

async fn send_one_webpush(
    sub: &AliveSub,
    item: &PushPendingItem,
    vapid_pem_pkcs8: &str,
    vapid_pub_b64u: &str,
    now: i64,
    jwt_cache: &mut HashMap<String, String>,
) -> Result<(u16, Option<i64>), (&'static str, Option<u16>)> {
    let (endpoint, host) = check_endpoint(&sub.endpoint).map_err(|_| ("bad_endpoint", None))?;
    if !check_subscription_keys(&sub.p256dh, &sub.auth) {
        return Err(("bad_key", None));
    }
    let payload_str = push_build_payload(item).map_err(|r| (r, None))?;
    let body = encrypt_random(&sub.p256dh, &sub.auth, payload_str.as_bytes())
        .map_err(|_| ("bad_key", None))?;
    if body.len() > PUSH_MAX_BODY {
        return Err(("too_large", None));
    }

    let aud = audience_of(&endpoint).map_err(|_| ("bad_endpoint", None))?;
    let jwt = match jwt_cache.get(&aud) {
        Some(cached) => cached.clone(),
        None => {
            let signed = vapid_jwt(&aud, VAPID_SUBJECT, now + PUSH_JWT_LIFETIME, vapid_pem_pkcs8)
                .map_err(|_| ("no_key", None))?;
            jwt_cache.insert(aud, signed.clone());
            signed
        }
    };

    let public_ip = resolve_public_ip(&host)
        .await
        .map_err(|_| ("private_ip", None))?;

    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(3))
        .timeout(Duration::from_secs(10))
        .user_agent("qaredi-push/1")
        .resolve(&host, SocketAddr::new(public_ip, 443))
        .build()
        .map_err(|_| ("fetch_failed", None))?;

    let ttl = if item.kind == "digest" {
        PUSH_TTL_DIGEST
    } else {
        PUSH_TTL_NOW
    };
    let mut req = client
        .post(&endpoint)
        .header("Content-Type", "application/octet-stream")
        .header("Content-Encoding", "aes128gcm")
        .header("TTL", ttl)
        .header("Authorization", format!("vapid t={jwt}, k={vapid_pub_b64u}"));
    if matches!(item.kind.as_str(), "alert" | "more" | "test") {
        req = req.header("Urgency", "high");
    }

    let mut resp = req.body(body).send().await.map_err(|_| ("fetch_failed", None))?;
    let status = resp.status().as_u16();
    let retry_after = resp
        .headers()
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| parse_retry_after(s, now));

    if (300..400).contains(&status) {
        return Err(("redirect", Some(status)));
    }

    let mut received = 0usize;
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|_| ("fetch_failed", Some(status)))?
    {
        received += chunk.len();
        if received > PUSH_MAX_RESPONSE {
            return Err(("too_large", Some(status)));
        }
    }

    Ok((status, retry_after))
}

// ─── 3. `cmd_vapid_keygen` (`scripts/vapid_keygen.php`) ──────────────────────

pub async fn cmd_vapid_keygen(args: &[String]) -> i32 {
    let usage = || {
        eprintln!(
            "사용법: moa-server vapid-keygen --private-out <경로> --public-out <경로>\n        moa-server vapid-keygen --check --private <경로> --public <경로>"
        );
    };

    if has_flag(args, "check") {
        let priv_opt = option_val(args, "private");
        let pub_opt = option_val(args, "public");
        let (Some(priv_path), Some(pub_path)) = (priv_opt, pub_opt) else {
            usage();
            return EXIT_BAD_USAGE;
        };
        if !is_abs_clean_path(priv_path) || !is_abs_clean_path(pub_path) {
            usage();
            return EXIT_BAD_USAGE;
        }
        let Ok(priv_bytes) = read_prefix_bytes(Path::new(priv_path), 0, 8192) else {
            eprintln!("✖ 비밀 키를 읽지 못했다 (없음·권한·모양)");
            return EXIT_FAIL;
        };
        let Ok(raw_pub) = openssl_spki_raw_public_from_pem(&priv_bytes) else {
            eprintln!("✖ 비밀 키를 읽지 못했다 (없음·권한·모양)");
            return EXIT_FAIL;
        };
        let Some(file_pub) = read_public_key_file(Path::new(pub_path)) else {
            eprintln!("✖ 공개 키 파일을 읽지 못했거나 65바이트 P-256 점이 아니다");
            return EXIT_FAIL;
        };
        if file_pub != b64u_encode(&raw_pub) {
            eprintln!("✖ 두 파일이 한 쌍이 아니다");
            return EXIT_FAIL;
        }
        let fp = hex::encode(Sha256::digest(&raw_pub));
        println!("짝 맞음 · 공개 키 sha256 {}", &fp[..16]);
        return EXIT_OK;
    }

    let (Some(priv_out), Some(pub_out)) =
        (option_val(args, "private-out"), option_val(args, "public-out"))
    else {
        usage();
        return EXIT_BAD_USAGE;
    };
    if !is_abs_clean_path(priv_out) || !is_abs_clean_path(pub_out) || priv_out == pub_out {
        usage();
        return EXIT_BAD_USAGE;
    }

    let priv_p = Path::new(priv_out);
    let pub_p = Path::new(pub_out);
    if std::fs::symlink_metadata(priv_p).is_ok() || std::fs::symlink_metadata(pub_p).is_ok() {
        eprintln!(
            "✖ 키 파일이 이미 있다 — 덮어쓰지 않는다(키를 바꾸면 모든 기기를 다시 등록해야 한다)"
        );
        return EXIT_FAIL;
    }
    if !priv_p.parent().is_some_and(Path::is_dir) || !pub_p.parent().is_some_and(Path::is_dir) {
        eprintln!("✖ 쓸 폴더가 없다");
        return EXIT_FAIL;
    }

    let gen_out = match Command::new("openssl")
        .args([
            "genpkey",
            "-algorithm",
            "EC",
            "-pkeyopt",
            "ec_paramgen_curve:prime256v1",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
    {
        Ok(o) if o.status.success() => o.stdout,
        _ => {
            eprintln!("✖ 키를 만들지 못했다(openssl)");
            return EXIT_FAIL;
        }
    };

    let Ok(raw_pub) = openssl_spki_raw_public_from_pem(&gen_out) else {
        eprintln!("✖ 공개 키를 추출하지 못했다");
        return EXIT_FAIL;
    };

    match OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(priv_p)
    {
        Ok(mut f) => {
            if f.write_all(&gen_out).is_err() || f.flush().is_err() {
                eprintln!("✖ 비밀 키 파일을 쓰지 못했다");
                return EXIT_FAIL;
            }
        }
        Err(_) => {
            eprintln!("✖ 비밀 키 파일을 쓰지 못했다");
            return EXIT_FAIL;
        }
    }
    let _ = std::fs::set_permissions(priv_p, std::fs::Permissions::from_mode(0o600));

    let pub_line = format!("{}\n", b64u_encode(&raw_pub));
    match OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o644)
        .open(pub_p)
    {
        Ok(mut f) => {
            if f.write_all(pub_line.as_bytes()).is_err() || f.flush().is_err() {
                eprintln!("✖ 공개 키 파일을 쓰지 못했다");
                return EXIT_FAIL;
            }
        }
        Err(_) => {
            eprintln!("✖ 공개 키 파일을 쓰지 못했다");
            return EXIT_FAIL;
        }
    }
    let _ = std::fs::set_permissions(pub_p, std::fs::Permissions::from_mode(0o644));

    let fp = hex::encode(Sha256::digest(&raw_pub));
    println!(
        "만듦 — 비밀 키 0600 · 공개 키 0644 · 공개 키 sha256 {}",
        &fp[..16]
    );
    EXIT_OK
}

// ─── 4. `cmd_totp_code` (`scripts/totp_code.php`) ────────────────────────────

fn totp_usage(why: &str) {
    eprintln!("[사용법 오류] {why}");
    eprintln!("사용법: sudo php scripts/totp_code.php <base32 비밀>");
    eprintln!("  예)  sudo php scripts/totp_code.php JBSWY3DPEHPK3PXP");
    eprintln!("  표준입력으로:  printf '%s\\n' \"$sec\" | php scripts/totp_code.php -");
    eprintln!("  비밀은 홈 화면 「내 계정 → 2단계 인증 켜기」 가 보여 준 값입니다.");
    eprintln!("  주의: 비밀을 파일·셸 히스토리에 남기지 마세요.");
}

pub async fn cmd_totp_code(args: &[String]) -> i32 {
    let mut filtered: Vec<&str> = Vec::new();
    let mut i = 0usize;
    while i < args.len() {
        if args[i] == "--env-file" {
            i += 2;
            continue;
        }
        if args[i].starts_with("--env-file=") {
            i += 1;
            continue;
        }
        filtered.push(args[i].as_str());
        i += 1;
    }

    if filtered.is_empty() {
        totp_usage("비밀을 인자로 하나 주세요");
        return EXIT_MISMATCH;
    }
    if filtered.len() > 1 {
        totp_usage("인자는 비밀 하나뿐입니다");
        return EXIT_MISMATCH;
    }

    let raw = if filtered[0] == "-" {
        let mut line = String::new();
        let stdin = std::io::stdin();
        let mut handle = stdin.lock().take(256);
        let _ = handle.read_line(&mut line);
        line.trim_end_matches(&['\r', '\n'][..]).to_string()
    } else {
        filtered[0].to_string()
    };

    let secret: String = raw
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .map(|c| c.to_ascii_uppercase())
        .collect();

    if !is_valid_secret(&secret) {
        totp_usage("비밀은 base32 대문자(A-Z, 2-7) 16~64자입니다");
        return EXIT_MISMATCH;
    }

    let now = Utc::now().timestamp();
    let left = TOTP_PERIOD - now.rem_euclid(TOTP_PERIOD);
    let Some(code) = totp_code(&secret, now) else {
        eprintln!("[실패] 코드를 계산할 수 없습니다 — 비밀 형식을 확인하세요");
        return EXIT_MISMATCH;
    };

    println!("{code}");
    println!("남은 시간: {left}초 (30초마다 바뀝니다)");
    EXIT_OK
}

// ─── 5. `cmd_brand_icons` (`scripts/brand_icons.php`) ────────────────────────

struct TtfPoint {
    x: f64,
    y: f64,
    on_curve: bool,
}

struct TtfGlyph {
    x_min: i16,
    y_min: i16,
    x_max: i16,
    y_max: i16,
    contours: Vec<Vec<TtfPoint>>,
}

fn be_u16(data: &[u8], off: usize) -> Option<u16> {
    let b = data.get(off..off + 2)?;
    Some(u16::from_be_bytes([b[0], b[1]]))
}

fn be_i16(data: &[u8], off: usize) -> Option<i16> {
    let b = data.get(off..off + 2)?;
    Some(i16::from_be_bytes([b[0], b[1]]))
}

fn be_u32(data: &[u8], off: usize) -> Option<u32> {
    let b = data.get(off..off + 4)?;
    Some(u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
}

fn ttf_find_table<'a>(font: &'a [u8], tag: &[u8; 4]) -> Option<&'a [u8]> {
    let num_tables = be_u16(font, 4)? as usize;
    for i in 0..num_tables {
        let rec = 12 + i * 16;
        let t = font.get(rec..rec + 4)?;
        if t == tag {
            let offset = be_u32(font, rec + 8)? as usize;
            let len = be_u32(font, rec + 12)? as usize;
            return font.get(offset..offset + len);
        }
    }
    None
}

fn ttf_cmap_glyph(cmap: &[u8], ch: u32) -> Option<u16> {
    let num_sub = be_u16(cmap, 2)? as usize;
    for i in 0..num_sub {
        let rec = 4 + i * 8;
        let plat = be_u16(cmap, rec)?;
        let enc = be_u16(cmap, rec + 2)?;
        let off = be_u32(cmap, rec + 4)? as usize;
        if !((plat == 3 && (enc == 1 || enc == 10)) || plat == 0) {
            continue;
        }
        let fmt = be_u16(cmap, off)?;
        if fmt == 4 && ch <= 0xFFFF {
            let seg_count = (be_u16(cmap, off + 6)? / 2) as usize;
            let end_off = off + 14;
            let start_off = end_off + seg_count * 2 + 2;
            let delta_off = start_off + seg_count * 2;
            let range_off = delta_off + seg_count * 2;
            for s in 0..seg_count {
                let end_c = be_u16(cmap, end_off + s * 2)? as u32;
                let start_c = be_u16(cmap, start_off + s * 2)? as u32;
                if ch >= start_c && ch <= end_c {
                    let id_delta = be_i16(cmap, delta_off + s * 2)? as i32;
                    let id_ro = be_u16(cmap, range_off + s * 2)? as usize;
                    if id_ro == 0 {
                        return Some(((ch as i32 + id_delta) & 0xFFFF) as u16);
                    }
                    let g_off = range_off + s * 2 + id_ro + (ch - start_c) as usize * 2;
                    let gid = be_u16(cmap, g_off)?;
                    return Some(if gid == 0 {
                        0
                    } else {
                        ((gid as i32 + id_delta) & 0xFFFF) as u16
                    });
                }
            }
        } else if fmt == 12 {
            let n_groups = be_u32(cmap, off + 12)? as usize;
            for g in 0..n_groups {
                let rec_off = off + 16 + g * 12;
                let sc = be_u32(cmap, rec_off)?;
                let ec = be_u32(cmap, rec_off + 4)?;
                let sg = be_u32(cmap, rec_off + 8)?;
                if ch >= sc && ch <= ec {
                    return Some((sg + (ch - sc)) as u16);
                }
            }
        }
    }
    None
}

fn ttf_load_glyph_m(font: &[u8]) -> Result<TtfGlyph, String> {
    let head = ttf_find_table(font, b"head").ok_or("head table missing")?;
    let cmap = ttf_find_table(font, b"cmap").ok_or("cmap table missing")?;
    let loca = ttf_find_table(font, b"loca").ok_or("loca table missing")?;
    let glyf = ttf_find_table(font, b"glyf").ok_or("glyf table missing")?;
    let index_to_loc_fmt = be_i16(head, 50).ok_or("invalid head")?;

    let gid = ttf_cmap_glyph(cmap, 'm' as u32).ok_or("glyph 'm' not found in cmap")? as usize;
    let (g_start, g_end) = if index_to_loc_fmt == 0 {
        let a = be_u16(loca, gid * 2).ok_or("loca oob")? as usize * 2;
        let b = be_u16(loca, (gid + 1) * 2).ok_or("loca oob")? as usize * 2;
        (a, b)
    } else {
        let a = be_u32(loca, gid * 4).ok_or("loca oob")? as usize;
        let b = be_u32(loca, (gid + 1) * 4).ok_or("loca oob")? as usize;
        (a, b)
    };
    if g_end <= g_start {
        return Err("empty glyph 'm'".to_string());
    }
    let g = glyf.get(g_start..g_end).ok_or("glyf slice oob")?;
    let n_contours = be_i16(g, 0).ok_or("glyf header")?;
    if n_contours <= 0 {
        return Err("composite or empty glyph 'm' unsupported".to_string());
    }
    let nc = n_contours as usize;
    let x_min = be_i16(g, 2).ok_or("glyf")?;
    let y_min = be_i16(g, 4).ok_or("glyf")?;
    let x_max = be_i16(g, 6).ok_or("glyf")?;
    let y_max = be_i16(g, 8).ok_or("glyf")?;

    let mut end_pts = Vec::with_capacity(nc);
    for c in 0..nc {
        end_pts.push(be_u16(g, 10 + c * 2).ok_or("endPts")? as usize);
    }
    let n_pts = *end_pts.last().ok_or("no points")? + 1;
    let instr_len = be_u16(g, 10 + nc * 2).ok_or("instrLen")? as usize;
    let mut cursor = 10 + nc * 2 + 2 + instr_len;

    let mut flags = Vec::with_capacity(n_pts);
    while flags.len() < n_pts {
        let f = *g.get(cursor).ok_or("flags oob")?;
        cursor += 1;
        flags.push(f);
        if (f & 0x08) != 0 {
            let rep = *g.get(cursor).ok_or("repeat oob")? as usize;
            cursor += 1;
            for _ in 0..rep {
                if flags.len() < n_pts {
                    flags.push(f);
                }
            }
        }
    }

    let mut xs = Vec::with_capacity(n_pts);
    let mut cur_x: i32 = 0;
    for &f in &flags {
        let short = (f & 0x02) != 0;
        let same_or_pos = (f & 0x10) != 0;
        let dx: i32 = if short {
            let v = *g.get(cursor).ok_or("x oob")? as i32;
            cursor += 1;
            if same_or_pos { v } else { -v }
        } else if same_or_pos {
            0
        } else {
            let v = be_i16(g, cursor).ok_or("x16 oob")? as i32;
            cursor += 2;
            v
        };
        cur_x += dx;
        xs.push(cur_x as f64);
    }

    let mut ys = Vec::with_capacity(n_pts);
    let mut cur_y: i32 = 0;
    for &f in &flags {
        let short = (f & 0x04) != 0;
        let same_or_pos = (f & 0x20) != 0;
        let dy: i32 = if short {
            let v = *g.get(cursor).ok_or("y oob")? as i32;
            cursor += 1;
            if same_or_pos { v } else { -v }
        } else if same_or_pos {
            0
        } else {
            let v = be_i16(g, cursor).ok_or("y16 oob")? as i32;
            cursor += 2;
            v
        };
        cur_y += dy;
        ys.push(cur_y as f64);
    }

    let mut contours = Vec::with_capacity(nc);
    let mut start = 0usize;
    for &end_pt in &end_pts {
        let mut pts = Vec::new();
        for idx in start..=end_pt {
            pts.push(TtfPoint {
                x: xs[idx],
                y: ys[idx],
                on_curve: (flags[idx] & 0x01) != 0,
            });
        }
        contours.push(pts);
        start = end_pt + 1;
    }

    Ok(TtfGlyph {
        x_min,
        y_min,
        x_max,
        y_max,
        contours,
    })
}

fn flatten_glyph_edges(
    glyph: &TtfGlyph,
    map_x: impl Fn(f64) -> f64,
    map_y: impl Fn(f64) -> f64,
) -> Vec<((f64, f64), (f64, f64))> {
    let mut edges = Vec::new();
    for contour in &glyph.contours {
        if contour.len() < 2 {
            continue;
        }
        let mut expanded: Vec<TtfPoint> = Vec::with_capacity(contour.len() * 2);
        for i in 0..contour.len() {
            let p0 = &contour[i];
            let p1 = &contour[(i + 1) % contour.len()];
            expanded.push(TtfPoint {
                x: map_x(p0.x),
                y: map_y(p0.y),
                on_curve: p0.on_curve,
            });
            if !p0.on_curve && !p1.on_curve {
                expanded.push(TtfPoint {
                    x: map_x((p0.x + p1.x) * 0.5),
                    y: map_y((p0.y + p1.y) * 0.5),
                    on_curve: true,
                });
            }
        }
        let first_on = expanded.iter().position(|p| p.on_curve).unwrap_or(0);
        let n = expanded.len();
        let mut cur = (expanded[first_on].x, expanded[first_on].y);
        let mut idx = 1usize;
        while idx <= n {
            let p = &expanded[(first_on + idx) % n];
            if p.on_curve {
                let next = (p.x, p.y);
                edges.push((cur, next));
                cur = next;
                idx += 1;
            } else {
                let p2 = &expanded[(first_on + idx + 1) % n];
                let ctrl = (p.x, p.y);
                let end = (p2.x, p2.y);
                const STEPS: usize = 12;
                let mut prev = cur;
                for s in 1..=STEPS {
                    let t = s as f64 / STEPS as f64;
                    let mt = 1.0 - t;
                    let nx = mt * mt * cur.0 + 2.0 * mt * t * ctrl.0 + t * t * end.0;
                    let ny = mt * mt * cur.1 + 2.0 * mt * t * ctrl.1 + t * t * end.1;
                    edges.push((prev, (nx, ny)));
                    prev = (nx, ny);
                }
                cur = end;
                idx += 2;
            }
        }
    }
    edges
}

fn point_in_edges_nonzero(px: f64, py: f64, edges: &[((f64, f64), (f64, f64))]) -> bool {
    let mut winding: i32 = 0;
    for &((x0, y0), (x1, y1)) in edges {
        if y0 <= py {
            if y1 > py && ((x1 - x0) * (py - y0) - (px - x0) * (y1 - y0)) > 0.0 {
                winding += 1;
            }
        } else if y1 <= py && ((x1 - x0) * (py - y0) - (px - x0) * (y1 - y0)) < 0.0 {
            winding -= 1;
        }
    }
    winding != 0
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc ^= u32::from(b);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

fn adler32(data: &[u8]) -> u32 {
    const MOD: u32 = 65521;
    let mut s1 = 1u32;
    let mut s2 = 0u32;
    for &b in data {
        s1 = (s1 + u32::from(b)) % MOD;
        s2 = (s2 + s1) % MOD;
    }
    (s2 << 16) | s1
}

fn png_chunk(chunk_type: &[u8; 4], payload: &[u8], out: &mut Vec<u8>) {
    out.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    out.extend_from_slice(chunk_type);
    out.extend_from_slice(payload);
    let mut crc_buf = Vec::with_capacity(4 + payload.len());
    crc_buf.extend_from_slice(chunk_type);
    crc_buf.extend_from_slice(payload);
    out.extend_from_slice(&crc32(&crc_buf).to_be_bytes());
}

fn encode_rgb_png(width: usize, height: usize, rgb: &[u8]) -> Vec<u8> {
    let mut raw_scanlines = Vec::with_capacity(height * (1 + width * 3));
    for y in 0..height {
        raw_scanlines.push(0); // filter type 0 (None)
        let row_start = y * width * 3;
        raw_scanlines.extend_from_slice(&rgb[row_start..row_start + width * 3]);
    }

    // Valid zlib stream using uncompressed DEFLATE stored blocks (max 65535 bytes each)
    let mut zlib = Vec::with_capacity(raw_scanlines.len() + 64);
    zlib.push(0x78);
    zlib.push(0x01);
    let mut pos = 0usize;
    while pos < raw_scanlines.len() {
        let chunk_len = (raw_scanlines.len() - pos).min(65535);
        let is_last = pos + chunk_len == raw_scanlines.len();
        zlib.push(if is_last { 0x01 } else { 0x00 });
        let len_u16 = chunk_len as u16;
        zlib.extend_from_slice(&len_u16.to_le_bytes());
        zlib.extend_from_slice(&(!len_u16).to_le_bytes());
        zlib.extend_from_slice(&raw_scanlines[pos..pos + chunk_len]);
        pos += chunk_len;
    }
    zlib.extend_from_slice(&adler32(&raw_scanlines).to_be_bytes());

    let mut png = Vec::with_capacity(zlib.len() + 128);
    png.extend_from_slice(b"\x89PNG\r\n\x1a\n");
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&(width as u32).to_be_bytes());
    ihdr.extend_from_slice(&(height as u32).to_be_bytes());
    ihdr.push(8); // bit depth
    ihdr.push(2); // RGB
    ihdr.push(0); // compression
    ihdr.push(0); // filter
    ihdr.push(0); // interlace
    png_chunk(b"IHDR", &ihdr, &mut png);
    png_chunk(b"IDAT", &zlib, &mut png);
    png_chunk(b"IEND", &[], &mut png);
    png
}

fn render_brand_icon_png(size: usize, glyph: &TtfGlyph) -> Vec<u8> {
    let scale = 4usize;
    let big = size * scale;
    let m_units_w = (glyph.x_max - glyph.x_min).max(1) as f64;
    let m_units_h = (glyph.y_max - glyph.y_min).max(1) as f64;
    let px_scale = (big as f64 * 0.42) / m_units_w;
    let m_w = m_units_w * px_scale;
    let m_h = m_units_h * px_scale;

    let dot = (big as f64 * 0.11).round();
    let gap = (big as f64 * 0.02).round();
    let group_w = m_w + gap + dot;
    let x0 = (big as f64 - group_w) * 0.5;
    let baseline = (big as f64 - m_h) * 0.5 + (glyph.y_max as f64) * px_scale;

    let x_min_f = glyph.x_min as f64;
    let edges = flatten_glyph_edges(
        glyph,
        |gx| x0 + (gx - x_min_f) * px_scale,
        |gy| baseline - gy * px_scale,
    );

    let cx = x0 + m_w + gap + dot * 0.5;
    let cy = baseline - dot * 0.5;
    let r2 = (dot * 0.5) * (dot * 0.5);

    let mut big_rgb = vec![0u8; big * big * 3];
    for y in 0..big {
        let py = y as f64 + 0.5;
        let dy = py - cy;
        for x in 0..big {
            let px = x as f64 + 0.5;
            let dx = px - cx;
            let color = if dx * dx + dy * dy <= r2 {
                [0xf5u8, 0x9e, 0x0b]
            } else if point_in_edges_nonzero(px, py, &edges) {
                [0xffu8, 0xff, 0xff]
            } else {
                [0x6du8, 0x28, 0xd9]
            };
            let idx = (y * big + x) * 3;
            big_rgb[idx..idx + 3].copy_from_slice(&color);
        }
    }

    // 4x4 box downsample to size x size
    let mut small_rgb = vec![0u8; size * size * 3];
    for y in 0..size {
        for x in 0..size {
            let mut sum = [0u32; 3];
            for sy in 0..scale {
                for sx in 0..scale {
                    let idx = ((y * scale + sy) * big + (x * scale + sx)) * 3;
                    sum[0] += u32::from(big_rgb[idx]);
                    sum[1] += u32::from(big_rgb[idx + 1]);
                    sum[2] += u32::from(big_rgb[idx + 2]);
                }
            }
            let out_idx = (y * size + x) * 3;
            let div = (scale * scale) as u32;
            small_rgb[out_idx] = ((sum[0] + div / 2) / div) as u8;
            small_rgb[out_idx + 1] = ((sum[1] + div / 2) / div) as u8;
            small_rgb[out_idx + 2] = ((sum[2] + div / 2) / div) as u8;
        }
    }

    encode_rgb_png(size, size, &small_rgb)
}

fn detect_repo_root(explicit: Option<&str>) -> PathBuf {
    if let Some(r) = explicit {
        return PathBuf::from(r);
    }
    for candidate in [".", "..", "/srv/moa", "/var/www/qaredi/tbox-v2"] {
        let p = Path::new(candidate);
        if p.join("public/assets").is_dir() {
            return p.to_path_buf();
        }
    }
    PathBuf::from(".")
}

pub async fn cmd_brand_icons(args: &[String]) -> i32 {
    let root = detect_repo_root(option_val(args, "root"));
    let fonts = [
        "/usr/share/fonts/truetype/liberation/LiberationSerif-BoldItalic.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSerif-Bold.ttf",
    ];
    let Some(font_path) = fonts.iter().copied().find(|p| Path::new(p).is_file()) else {
        eprintln!("serif 글꼴을 찾지 못했습니다");
        return EXIT_FAIL;
    };

    let font_bytes = match std::fs::read(font_path) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("글꼴 읽기 실패({font_path}): {e}");
            return EXIT_FAIL;
        }
    };
    let glyph = match ttf_load_glyph_m(&font_bytes) {
        Ok(g) => g,
        Err(e) => {
            eprintln!("글꼴 해석 실패({font_path}): {e}");
            return EXIT_FAIL;
        }
    };

    for size in [192usize, 512usize] {
        let png = render_brand_icon_png(size, &glyph);
        let out_path = root.join(format!("public/assets/qaredi-icon-{size}.png"));
        if let Err(e) = std::fs::write(&out_path, &png) {
            eprintln!("쓰지 못했습니다: qaredi-icon-{size}.png ({e})");
            return EXIT_FAIL;
        }
        println!("qaredi-icon-{size}.png {} bytes", png.len());
    }
    let font_name = Path::new(font_path)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(font_path);
    println!("font {font_name}");
    EXIT_OK
}

// ─── 6. `cmd_seed_users` (`scripts/seed_users.php`) ──────────────────────────

async fn fetch_team_id(pool: &PgPool, name: &str) -> Result<i64, ()> {
    match sqlx::query_scalar::<_, i64>("SELECT id FROM teams WHERE name = $1")
        .bind(name)
        .fetch_optional(pool)
        .await
    {
        Ok(Some(id)) => Ok(id),
        Ok(None) => {
            eprintln!("팀을 찾을 수 없습니다: {name} (db/seed.sql 을 먼저 적용하세요)");
            Err(())
        }
        Err(e) => {
            eprintln!("팀 조회 오류: {e}");
            Err(())
        }
    }
}

pub async fn cmd_seed_users(args: &[String]) -> i32 {
    let explicit_env = option_val(args, "env-file").map(Path::new);
    let mut filtered: Vec<&str> = Vec::new();
    let mut i = 0usize;
    while i < args.len() {
        if args[i] == "--env-file" {
            i += 2;
            continue;
        }
        if args[i].starts_with("--env-file=") {
            i += 1;
            continue;
        }
        filtered.push(args[i].as_str());
        i += 1;
    }

    let seed_mode = if filtered.is_empty() {
        "all"
    } else if filtered == ["--no-qa"] {
        "no-qa"
    } else if filtered == ["--claude-only"] {
        "claude-only"
    } else {
        eprintln!("[사용법 오류] 모르는 인자입니다 (정확히 일치하는 인자 하나만 받습니다)");
        eprintln!("사용법: sudo php scripts/seed_users.php                 시드 + 검토 계정(qa_·claude_)");
        eprintln!("        sudo php scripts/seed_users.php --no-qa         시드만 (운영 배포 — 검토 계정 0)");
        eprintln!("        sudo php scripts/seed_users.php --claude-only   claude_ 검토 계정 5개만");
        return EXIT_MISMATCH;
    };

    let (_, db) = match load_db_and_config(explicit_env).await {
        Ok(res) => res,
        Err(e) => {
            eprintln!("[실패] {e}");
            return EXIT_FAIL;
        }
    };

    let Ok(dev_team) = fetch_team_id(db.pool(), "개발팀").await else {
        return EXIT_FAIL;
    };
    let Ok(sales_team) = fetch_team_id(db.pool(), "영업팀").await else {
        return EXIT_FAIL;
    };

    let mut seed_accounts: Vec<(&'static str, &'static str, Option<i64>)> = vec![
        ("admin01", "Admin", None),
        ("manager01", "Manager", Some(dev_team)),
        ("employee01", "Employee", Some(dev_team)),
        ("employee02", "Employee", Some(sales_team)),
        ("guest01", "Guest", None),
    ];
    let qa_accounts: Vec<(&'static str, &'static str, Option<i64>)> = vec![
        ("qa_admin01", "Admin", None),
        ("qa_manager01", "Manager", Some(dev_team)),
        ("qa_employee01", "Employee", Some(dev_team)),
        ("qa_employee02", "Employee", Some(sales_team)),
        ("qa_guest01", "Guest", None),
    ];
    let claude_accounts: Vec<(&'static str, &'static str, Option<i64>)> = vec![
        ("claude_admin01", "Admin", None),
        ("claude_manager01", "Manager", Some(dev_team)),
        ("claude_employee01", "Employee", Some(dev_team)),
        ("claude_employee02", "Employee", Some(sales_team)),
        ("claude_guest01", "Guest", None),
    ];

    if seed_mode != "claude-only" {
        let usernames: Vec<String> = match sqlx::query_scalar("SELECT username FROM users")
            .fetch_all(db.pool())
            .await
        {
            Ok(u) => u,
            Err(e) => {
                eprintln!("계정 목록 조회 실패: {e}");
                return EXIT_FAIL;
            }
        };
        let humans = usernames
            .iter()
            .filter(|u| !is_review_account(u))
            .count();
        if humans > 0 {
            eprintln!(
                "시드 사람 계정은 만들지 않습니다 — 이 DB 에 사람 계정이 이미 {humans}개 있습니다(새 설치가 아닙니다 · d74). 검토 계정만 모드대로 확인합니다"
            );
            seed_accounts.clear();
        }
    }

    let targets = match seed_mode {
        "claude-only" => claude_accounts,
        "all" => {
            let mut all = seed_accounts;
            all.extend(qa_accounts);
            all.extend(claude_accounts);
            all
        }
        _ => seed_accounts,
    };

    let guest_days: i32 = 90;
    let mut lines = Vec::new();
    let Ok(mut tx) = db.pool().begin().await else {
        eprintln!("시드 계정을 만들지 못했습니다 (트랜잭션 시작 실패)");
        return EXIT_FAIL;
    };

    for (username, role, team_id) in targets {
        let exists: Option<i32> =
            match sqlx::query_scalar("SELECT 1 FROM users WHERE username = $1")
                .bind(username)
                .fetch_optional(&mut *tx)
                .await
            {
                Ok(v) => v,
                Err(_) => {
                    let _ = tx.rollback().await;
                    eprintln!("시드 계정을 만들지 못했습니다 (DB 는 되돌렸습니다)");
                    return EXIT_FAIL;
                }
            };
        if exists.is_some() {
            continue;
        }
        let plain = random_hex_token(8);
        let Ok(hash) = hash_argon2id_password(&plain) else {
            let _ = tx.rollback().await;
            eprintln!("시드 계정을 만들지 못했습니다 (비밀번호 해시 실패)");
            return EXIT_FAIL;
        };
        let ins = sqlx::query(
            "INSERT INTO users (username, password_hash, role, team_id, expires_at, \
                                must_change_password, mfa_setup_required) \
             VALUES ($1, $2, $3, $4, \
                     CASE WHEN $5 = 'Guest' \
                          THEN now() + make_interval(days => $6) \
                          ELSE NULL \
                     END, \
                     true, true)",
        )
        .bind(username)
        .bind(&hash)
        .bind(role)
        .bind(team_id)
        .bind(role)
        .bind(guest_days)
        .execute(&mut *tx)
        .await;
        if ins.is_err() {
            let _ = tx.rollback().await;
            eprintln!("시드 계정을 만들지 못했습니다 (DB 는 되돌렸습니다)");
            return EXIT_FAIL;
        }
        lines.push(format!("{username} {role} {plain}"));
    }

    if tx.commit().await.is_err() {
        eprintln!("시드 계정을 만들지 못했습니다 (DB 는 되돌렸습니다)");
        return EXIT_FAIL;
    }

    if lines.is_empty() {
        println!("건너뜀 — 새로 만들 계정이 없습니다");
        return EXIT_OK;
    }
    println!("{}", lines.join("\n"));
    EXIT_OK
}

// ─── 7. `cmd_review_account_setup` (`scripts/review_account_setup.php`) ──────

const RAS_ORIGIN: &str = "http://127.0.0.1:8080";
const RAS_BASE_PATH: &str = "/tbox";
const RAS_SEED_FILE: &str = "/etc/tbox-v2/seed-accounts.txt";
const RAS_TOTP_FILE: &str = "/etc/tbox-v2/qa-totp.txt";
const RAS_PENDING_FILE: &str = "/etc/tbox-v2/.f71-pending";
const RAS_COOKIE: &str = "__Host-tbox_session";
const RAS_MAX_BODY: usize = 1_048_576;
const RAS_EDGE_SECONDS: i64 = 3;

fn ras_account_spec(username: &str) -> Option<(&'static str, Option<&'static str>, bool)> {
    match username {
        "claude_admin01" => Some(("Admin", None, false)),
        "claude_manager01" => Some(("Manager", Some("개발팀"), false)),
        "claude_employee01" => Some(("Employee", Some("개발팀"), false)),
        "claude_employee02" => Some(("Employee", Some("영업팀"), false)),
        "claude_guest01" => Some(("Guest", None, true)),
        _ => None,
    }
}

fn ras_usage(why: &str) {
    eprintln!("[사용법 오류] {why}");
    eprintln!("사용법: sudo php scripts/review_account_setup.php <계정> [<계정> …]");
    eprintln!("  계정: claude_admin01 · claude_manager01 · claude_employee01 · claude_employee02 · claude_guest01");
}

fn ras_prepare_fail(why: &str) -> i32 {
    eprintln!("[준비 실패] {why}");
    EXIT_BAD_USAGE
}

fn ras_check_secret_file(path: &Path) -> Result<(), String> {
    let base = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("file");
    let lmeta = std::fs::symlink_metadata(path)
        .map_err(|_| format!("{base} 이 일반 파일이 아니다"))?;
    if lmeta.file_type().is_symlink() || !lmeta.file_type().is_file() {
        return Err(format!("{base} 이 일반 파일이 아니다"));
    }
    if lmeta.uid() != 0 || (lmeta.mode() & 0o777) != 0o600 {
        return Err(format!("{base} 이 root 소유 0600 이 아니다"));
    }
    Ok(())
}

fn ras_read(path: &Path) -> Result<String, String> {
    ras_check_secret_file(path)?;
    let base = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("file");
    std::fs::read_to_string(path).map_err(|_| format!("{base} 을 읽지 못했다"))
}

fn ras_find_line(
    raw: &str,
    username: &str,
    fields: usize,
    file_label: &str,
) -> Result<Option<Vec<String>>, String> {
    let mut found: Option<Vec<String>> = None;
    for line in raw.lines() {
        let cols: Vec<String> = line.trim().split_whitespace().map(str::to_string).collect();
        if cols.first().map(String::as_str) != Some(username) {
            continue;
        }
        if found.is_some() {
            return Err(format!(
                "{file_label} 에 {username} 줄이 둘 이상 있다 — 손으로 확인"
            ));
        }
        if cols.len() != fields {
            return Err(format!(
                "{file_label} 의 {username} 줄 칸 수가 {fields} 가 아니다"
            ));
        }
        found = Some(cols);
    }
    Ok(found)
}

fn ras_replace_file(path: &Path, content: &str) -> Result<(), String> {
    cli_write_private(path, content)?;
    ras_check_secret_file(path)
}

fn ras_pending_put(username: &str, kind: &str, value: &str) -> Result<(), String> {
    ras_replace_file(
        Path::new(RAS_PENDING_FILE),
        &format!("{username} {kind} {value}\n"),
    )
}

fn ras_pending_clear() -> Result<(), String> {
    let p = Path::new(RAS_PENDING_FILE);
    if p.is_file() {
        std::fs::remove_file(p)
            .map_err(|_| "보류 파일을 지우지 못했다 — 손으로 지운다".to_string())?;
    }
    Ok(())
}

fn ras_seed_set_password(
    username: &str,
    role: &str,
    new_password: &str,
) -> Result<(), String> {
    let seed_path = Path::new(RAS_SEED_FILE);
    let raw = ras_read(seed_path)?;
    let mut lines: Vec<String> = raw.split('\n').map(str::to_string).collect();
    let mut hits = 0usize;
    for line in &mut lines {
        let first = line.trim().split_whitespace().next();
        if first == Some(username) {
            *line = format!("{username} {role} {new_password}");
            hits += 1;
        }
    }
    if hits != 1 {
        return Err(format!(
            "seed-accounts.txt 에서 {username} 줄을 하나로 찾지 못했다"
        ));
    }
    ras_replace_file(seed_path, &lines.join("\n"))
}

fn ras_totp_append(username: &str, secret: &str) -> Result<(), String> {
    let totp_path = Path::new(RAS_TOTP_FILE);
    let mut raw = ras_read(totp_path)?;
    if ras_find_line(&raw, username, 2, "qa-totp.txt")?.is_some() {
        return Err(format!(
            "qa-totp.txt 에 {username} 줄이 이미 있다 — 손으로 확인"
        ));
    }
    if !raw.is_empty() && !raw.ends_with('\n') {
        raw.push('\n');
    }
    raw.push_str(&format!("{username} {secret}\n"));
    ras_replace_file(totp_path, &raw)
}

struct RasSession {
    session: Option<String>,
    csrf: Option<String>,
    ua: String,
    client: reqwest::Client,
}

struct RasResp {
    status: u16,
    body: Option<Value>,
}

fn ras_err(r: &RasResp) -> String {
    let e = r
        .body
        .as_ref()
        .and_then(|v| v.get("error"))
        .and_then(|v| v.as_str())
        .map(|s| truncate_chars(s, 80))
        .unwrap_or_default();
    if e.is_empty() {
        format!("HTTP {}", r.status)
    } else {
        format!("HTTP {} 「{e}」", r.status)
    }
}

async fn ras_request(
    method: &str,
    path: &str,
    json_body: Option<Value>,
    s: &mut RasSession,
) -> Result<RasResp, String> {
    const ALLOWED_PATHS: &[&str] = &[
        "/api/login",
        "/api/me",
        "/api/me/password",
        "/api/me/mfa/enroll",
        "/api/me/mfa/confirm",
        "/api/logout",
        "/api/files",
    ];
    if !ALLOWED_PATHS.contains(&path) || !matches!(method, "GET" | "POST") {
        return Err("허용 목록 밖의 요청".to_string());
    }
    let url = format!("{RAS_ORIGIN}{RAS_BASE_PATH}{path}");
    let mut req = if method == "POST" {
        s.client.post(&url)
    } else {
        s.client.get(&url)
    };
    req = req
        .header("Accept", "application/json")
        .header("User-Agent", &s.ua);
    if let Some(sess) = &s.session {
        req = req.header("Cookie", format!("{RAS_COOKIE}={sess}"));
    }
    if method == "POST" {
        if let Some(csrf) = &s.csrf {
            req = req.header("X-CSRF-Token", csrf);
        }
    }
    if let Some(body) = json_body {
        let body_str = serde_json::to_string(&body).map_err(|e| format!("JSON 직렬화 실패: {e}"))?;
        req = req
            .header("Content-Type", "application/json")
            .body(body_str);
    }

    let mut resp = req
        .send()
        .await
        .map_err(|_| format!("{method} {RAS_BASE_PATH}{path} — 창구에 닿지 못했다"))?;
    let status = resp.status().as_u16();
    for val in resp.headers().get_all(reqwest::header::SET_COOKIE) {
        if let Ok(sc) = val.to_str() {
            let first_part = sc.split(';').next().unwrap_or("").trim();
            if let Some(eq_pos) = first_part.find('=') {
                let cname = first_part[..eq_pos].trim();
                let cval = first_part[eq_pos + 1..].trim();
                if cname.eq_ignore_ascii_case(RAS_COOKIE) {
                    s.session = if is_hex64(cval) {
                        Some(cval.to_string())
                    } else {
                        None
                    };
                }
            }
        }
    }

    let mut raw = Vec::new();
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|_| format!("{method} {RAS_BASE_PATH}{path} — 응답 읽기 실패"))?
    {
        let remaining = RAS_MAX_BODY.saturating_sub(raw.len());
        if remaining == 0 {
            break;
        }
        let take = chunk.len().min(remaining);
        raw.extend_from_slice(&chunk[..take]);
        if raw.len() >= RAS_MAX_BODY {
            break;
        }
    }
    let body = if raw.is_empty() {
        None
    } else {
        serde_json::from_slice::<Value>(&raw).ok()
    };
    Ok(RasResp { status, body })
}

async fn ras_me(s: &mut RasSession, username: &str) -> Result<Value, String> {
    let r = ras_request("GET", "/api/me", None, s).await?;
    let uname_ok = r
        .body
        .as_ref()
        .and_then(|v| v.get("username"))
        .and_then(|v| v.as_str())
        == Some(username);
    if r.status != 200 || !uname_ok {
        return Err(format!("GET /api/me 가 기대와 다르다 ({})", ras_err(&r)));
    }
    let body = r.body.unwrap_or(Value::Null);
    let csrf = body
        .get("csrf_token")
        .and_then(|v| v.as_str())
        .filter(|c| is_hex64(c))
        .ok_or_else(|| "GET /api/me 에 CSRF 토큰이 없다".to_string())?;
    s.csrf = Some(csrf.to_string());
    Ok(body)
}

async fn ras_logout(s: &mut RasSession) -> bool {
    if s.session.is_none() || s.csrf.is_none() {
        return false;
    }
    let res = ras_request("POST", "/api/logout", Some(json!({})), s).await;
    s.session = None;
    s.csrf = None;
    matches!(res, Ok(r) if r.status == 200)
}

async fn ras_avoid_window_edge() {
    let left = TOTP_PERIOD - Utc::now().timestamp().rem_euclid(TOTP_PERIOD);
    if left <= RAS_EDGE_SECONDS {
        println!("    · 2단계 창이 {left}초 남아 다음 창까지 기다림");
        tokio::time::sleep(Duration::from_secs((left + 1) as u64)).await;
    }
}

async fn ras_wait_after_step(used_step: i64) -> Result<(), String> {
    let target = (used_step + 1) * TOTP_PERIOD + 1;
    let wait = target - Utc::now().timestamp();
    if wait > 0 {
        println!("    · 쓴 코드의 창이 닫힐 때까지 {wait}초 기다림 (R-45)");
        tokio::time::sleep(Duration::from_secs(wait as u64)).await;
    }
    if Utc::now().timestamp().div_euclid(TOTP_PERIOD) <= used_step {
        return Err("시계가 기다린 만큼 가지 않았다 — 코드를 보내지 않는다".to_string());
    }
    ras_avoid_window_edge().await;
    Ok(())
}

async fn ras_setup_account(
    username: &str,
    ua: &str,
    client: &reqwest::Client,
) -> Result<&'static str, String> {
    let (want_role, want_team, public_only) = ras_account_spec(username)
        .ok_or_else(|| "알 수 없는 검토 계정".to_string())?;
    let mut s = RasSession {
        session: None,
        csrf: None,
        ua: ua.to_string(),
        client: client.clone(),
    };

    if ras_find_line(&ras_read(Path::new(RAS_TOTP_FILE))?, username, 2, "qa-totp.txt")?.is_some()
    {
        println!("  {username} — qa-totp.txt 에 이미 줄이 있다: 끝난 계정으로 보고 건너뜀 (요청 0)");
        return Ok("skipped");
    }

    let seed = ras_find_line(
        &ras_read(Path::new(RAS_SEED_FILE))?,
        username,
        3,
        "seed-accounts.txt",
    )?
    .ok_or_else(|| {
        format!("seed-accounts.txt 에 {username} 줄이 없다 (seed_users.php --claude-only 먼저)")
    })?;
    if seed[1] != want_role {
        return Err("seed-accounts.txt 의 역할이 표와 다르다".to_string());
    }
    let mut password = seed[2].clone();

    let res = ras_setup_account_inner(
        username,
        want_role,
        want_team,
        public_only,
        &mut password,
        &mut s,
    )
    .await;
    if res.is_err() {
        let _ = ras_logout(&mut s).await;
    }
    res
}

async fn ras_setup_account_inner(
    username: &str,
    want_role: &str,
    want_team: Option<&str>,
    public_only: bool,
    password: &mut String,
    s: &mut RasSession,
) -> Result<&'static str, String> {
    // 1. Login
    let r = ras_request(
        "POST",
        "/api/login",
        Some(json!({ "username": username, "password": password })),
        s,
    )
    .await?;
    let login_ok = r.status == 200
        && r.body.as_ref().and_then(|v| v.get("ok")).and_then(|v| v.as_bool()) == Some(true)
        && s.session.is_some();
    if !login_ok {
        if r.status == 401
            && r.body
                .as_ref()
                .and_then(|v| v.get("mfa_required"))
                .and_then(|v| v.as_bool())
                == Some(true)
        {
            return Err("이미 2단계가 켜져 있는데 qa-totp.txt 에 줄이 없다 — 손으로 확인 (재시도하지 않음)".to_string());
        }
        return Err(format!("① 로그인 실패 ({}) — 재시도하지 않음", ras_err(&r)));
    }
    let next_dbg = r
        .body
        .as_ref()
        .and_then(|v| v.get("next"))
        .map(|v| v.to_string())
        .unwrap_or_else(|| "null".to_string());
    println!("  {username} ① 로그인 200 · next={next_dbg}");
    let mut me = ras_me(s, username).await?;

    // 2. Password change
    if me.get("must_change_password").and_then(|v| v.as_bool()) == Some(true) {
        let new_pw = random_hex_token(16);
        if new_pw == *password {
            return Err("새 비밀번호가 옛것과 같다(있을 수 없는 일) — 보내지 않는다".to_string());
        }
        ras_pending_put(username, "password", &new_pw)?;
        let r = ras_request(
            "POST",
            "/api/me/password",
            Some(json!({ "current": password, "new": new_pw })),
            s,
        )
        .await?;
        let ok = r.status == 200
            && r.body.as_ref().and_then(|v| v.get("ok")).and_then(|v| v.as_bool()) == Some(true);
        if !ok {
            return Err(format!(
                "② 비밀번호 변경 실패 ({}) — 재시도하지 않음 · 보류 파일에 새 비밀번호가 남았다 (서버에 반영됐는지 손으로 확인한 뒤 지운다)",
                ras_err(&r)
            ));
        }
        if let Err(e) = ras_seed_set_password(username, want_role, &new_pw) {
            return Err(format!(
                "② 서버의 비밀번호는 바뀌었는데 seed-accounts.txt 에 적지 못했다 — Admin 재발급(F-10)이 필요하다 ({e})"
            ));
        }
        ras_pending_clear()?;
        *password = new_pw;
        println!(
            "  {username} ② 비밀번호 변경 200 · seed-accounts.txt 의 그 줄을 바꿈 (임시 비밀번호 수명 끝, R-33)"
        );
        me = ras_me(s, username).await?;
    } else {
        println!("  {username} ② 비밀번호는 이미 바뀌어 있다 — 건너뜀");
    }

    // 3-4. MFA enroll & confirm
    if me.get("mfa_enabled").and_then(|v| v.as_bool()) == Some(true) {
        return Err("2단계가 이미 켜져 있는데 qa-totp.txt 에 줄이 없다 — 손으로 확인".to_string());
    }
    let r = ras_request("POST", "/api/me/mfa/enroll", Some(json!({})), s).await?;
    let secret = r
        .body
        .as_ref()
        .and_then(|v| v.get("secret"))
        .and_then(|v| v.as_str())
        .map(str::to_string);
    let Some(secret) = secret.filter(|sec| is_valid_secret(sec)) else {
        return Err(format!("③ 2단계 등록 실패 (HTTP {}) — 재시도하지 않음", r.status));
    };
    if r.status != 200 {
        return Err(format!("③ 2단계 등록 실패 (HTTP {}) — 재시도하지 않음", r.status));
    }
    println!("  {username} ③ 2단계 등록 200 (비밀은 메모리에만)");

    ras_avoid_window_edge().await;
    let now_ts = Utc::now().timestamp();
    let used_step = now_ts.div_euclid(TOTP_PERIOD);
    let code = totp_code(&secret, now_ts)
        .ok_or_else(|| "TOTP 코드 계산 실패".to_string())?;
    ras_pending_put(username, "totp", &secret)?;
    let r = ras_request(
        "POST",
        "/api/me/mfa/confirm",
        Some(json!({ "otp": code })),
        s,
    )
    .await?;
    let ok = r.status == 200
        && r.body.as_ref().and_then(|v| v.get("ok")).and_then(|v| v.as_bool()) == Some(true);
    if !ok {
        return Err(format!(
            "④ 2단계 확정 실패 ({}) — 재시도하지 않음(실패 1회로 세였을 수 있다)",
            ras_err(&r)
        ));
    }
    if let Err(e) = ras_totp_append(username, &secret) {
        return Err(format!(
            "④ 2단계는 켜졌는데 qa-totp.txt 에 적지 못했다 — Admin 의 2단계 초기화(F-16)가 필요하다 ({e})"
        ));
    }
    ras_pending_clear()?;
    println!("  {username} ④ 2단계 확정 200 · qa-totp.txt 에 한 줄 덧붙임");

    // 6. Logout -> wait next window -> login with files -> verify /api/me (+ /api/files for Guest)
    if !ras_logout(s).await {
        return Err("⑥ 로그아웃이 200 이 아니다".to_string());
    }
    ras_wait_after_step(used_step).await?;

    let seed2 = ras_find_line(
        &ras_read(Path::new(RAS_SEED_FILE))?,
        username,
        3,
        "seed-accounts.txt",
    )?;
    let totp2 = ras_find_line(
        &ras_read(Path::new(RAS_TOTP_FILE))?,
        username,
        2,
        "qa-totp.txt",
    )?;
    let (Some(seed2), Some(totp2)) = (seed2, totp2) else {
        return Err("⑥ 두 파일에서 그 계정 줄을 다시 읽지 못했다".to_string());
    };
    if !is_valid_secret(&totp2[1]) {
        return Err("⑥ 두 파일에서 그 계정 줄을 다시 읽지 못했다".to_string());
    }
    let code2 = totp_code(&totp2[1], Utc::now().timestamp())
        .ok_or_else(|| "TOTP 코드 계산 실패".to_string())?;
    let r = ras_request(
        "POST",
        "/api/login",
        Some(json!({ "username": username, "password": seed2[2], "otp": code2 })),
        s,
    )
    .await?;
    let ok2 = r.status == 200
        && r.body.as_ref().and_then(|v| v.get("ok")).and_then(|v| v.as_bool()) == Some(true)
        && s.session.is_some();
    if !ok2 {
        return Err(format!(
            "⑥ 새 비밀번호 + 새 코드 로그인 실패 ({}) — 재시도하지 않음",
            ras_err(&r)
        ));
    }
    let next_val = r.body.as_ref().and_then(|v| v.get("next"));
    if next_val != Some(&Value::Null) {
        return Err(format!(
            "⑥ 로그인은 됐지만 절차가 남아 있다 (next={})",
            next_val.map(|v| v.to_string()).unwrap_or_else(|| "missing".to_string())
        ));
    }
    let me2 = ras_me(s, username).await?;
    let got_role = me2.get("role").and_then(|v| v.as_str());
    let got_team = me2.get("team_name").and_then(|v| v.as_str());
    if got_role != Some(want_role) || got_team != want_team {
        return Err(format!(
            "⑥ 역할·팀이 표와 다르다 (역할 {:?} · 팀 {:?})",
            got_role, got_team
        ));
    }
    if me2.get("must_change_password").and_then(|v| v.as_bool()) != Some(false)
        || me2.get("mfa_setup_required").and_then(|v| v.as_bool()) != Some(false)
        || me2.get("mfa_enabled").and_then(|v| v.as_bool()) != Some(true)
    {
        return Err("⑥ 절차 플래그가 다 내려가지 않았다".to_string());
    }
    println!(
        "  {username} ⑥ 다시 로그인 200 · GET /api/me 200 · 역할 {want_role} · 팀 {} · 2단계 켜짐 · 절차 끝",
        want_team.unwrap_or("없음")
    );

    if public_only {
        let r = ras_request("GET", "/api/files", None, s).await?;
        let files = r
            .body
            .as_ref()
            .and_then(|v| v.get("files"))
            .and_then(|v| v.as_array());
        let Some(files) = files else {
            return Err(format!(
                "⑥ Guest 목록 GET /api/files 가 200 이 아니다 ({})",
                ras_err(&r)
            ));
        };
        if r.status != 200 {
            return Err(format!(
                "⑥ Guest 목록 GET /api/files 가 200 이 아니다 ({})",
                ras_err(&r)
            ));
        }
        let mut levels: Vec<String> = Vec::new();
        for f in files {
            let lvl = f
                .get("access_level")
                .and_then(|v| v.as_str())
                .unwrap_or("?");
            levels.push(lvl.to_string());
        }
        let not_public = levels.iter().filter(|l| l.as_str() != "public").count();
        let mut uniq_levels: Vec<&str> = Vec::new();
        for l in &levels {
            if !uniq_levels.contains(&l.as_str()) {
                uniq_levels.push(l.as_str());
            }
        }
        let total = r
            .body
            .as_ref()
            .and_then(|v| v.get("total"))
            .and_then(|v| v.as_i64())
            .unwrap_or(-1);
        println!(
            "  {username} ⑥ Guest 목록(루트 1쪽) {}행 · 전체 {}건 · 등급 {} · public 아닌 행 {}",
            files.len(),
            total,
            if uniq_levels.is_empty() {
                "없음".to_string()
            } else {
                uniq_levels.join(",")
            },
            not_public
        );
        if not_public != 0 {
            return Err("⑥ Guest 에게 public 이 아닌 행이 보인다 — 멈춘다".to_string());
        }
    }

    if !ras_logout(s).await {
        return Err("⑥ 마지막 로그아웃이 200 이 아니다".to_string());
    }
    Ok("done")
}

pub async fn cmd_review_account_setup(args: &[String]) -> i32 {
    if args.is_empty() {
        ras_usage("계정 이름을 하나 이상 주세요");
        return EXIT_MISMATCH;
    }
    let mut targets: Vec<&str> = Vec::new();
    for arg in args {
        if ras_account_spec(arg).is_none() {
            ras_usage("표 밖의 이름이 있습니다 (claude_ 접두 5개만 받습니다)");
            return EXIT_MISMATCH;
        }
        if targets.contains(&arg.as_str()) {
            ras_usage("같은 계정을 두 번 주었습니다");
            return EXIT_MISMATCH;
        }
        targets.push(arg.as_str());
    }

    if nix_geteuid_from_proc() != Some(0) {
        return ras_prepare_fail("root 로 실행해야 합니다 (두 비밀 파일이 0600 root)");
    }

    let _lock = match acquire_push_lock(Path::new("/etc/tbox-v2/.f71-setup.lock")) {
        Ok(Some(g)) => g,
        Ok(None) => return ras_prepare_fail("같은 명령이 이미 돌고 있습니다"),
        Err(e) => return ras_prepare_fail(&e),
    };

    if let Err(e) = ras_check_secret_file(Path::new(RAS_SEED_FILE)) {
        return ras_prepare_fail(&e);
    }
    if let Err(e) = ras_check_secret_file(Path::new(RAS_TOTP_FILE)) {
        return ras_prepare_fail(&e);
    }
    if std::fs::symlink_metadata(RAS_PENDING_FILE).is_ok() {
        return ras_prepare_fail(
            "/etc/tbox-v2/.f71-pending 가 남아 있다 — 앞 실행이 비밀번호 변경·2단계 확정 도중 멈췄다. 그 값이 서버에 들어갔는지 확인해 두 파일에 옮겨 적은 뒤 지우고 다시 돌린다",
        );
    }

    let client = match reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(20))
        .build()
    {
        Ok(c) => c,
        Err(e) => return ras_prepare_fail(&format!("HTTP 클라이언트 초기화 실패: {e}")),
    };

    let kst_today = Utc::now().with_timezone(&kst_offset()).format("%Y-%m-%d");
    let ua = format!("tbox-review/{kst_today}");
    println!("== F-71 검토 계정 첫 로그인 절차 — {RAS_ORIGIN}{RAS_BASE_PATH} · UA {ua}");
    println!("   대상: {}", targets.join(" "));

    let mut done = 0usize;
    let mut skipped = 0usize;
    for username in targets {
        match ras_setup_account(username, &ua, &client).await {
            Ok("done") => done += 1,
            Ok(_) => skipped += 1,
            Err(e) => {
                eprintln!("[멈춤] {username} — {e}");
                eprintln!(
                    "       이 계정에서 멈추고 다음 계정으로 넘어가지 않는다 (R-48). 끝난 계정 {done} · 건너뜀 {skipped}"
                );
                return EXIT_FAIL;
            }
        }
    }

    println!("== 끝 — 절차를 마친 계정 {done} · 이미 끝나 건너뜀 {skipped}");
    EXIT_OK
}

// ─── 8. `cmd_backfill_search` (`scripts/qf2_backfill_search.php`) ─────────────

const QF2_BATCH: i64 = 500;

#[derive(sqlx::FromRow)]
struct PageBackfillRow {
    id: i64,
    title: String,
    plain_text: String,
    tags: Value,
    sig: String,
    vsig: String,
}

#[derive(sqlx::FromRow)]
struct CommentBackfillRow {
    id: i64,
    body: String,
    sig: String,
    vsig: String,
}

async fn run_search_backfill_batch(
    pool: &PgPool,
    dry: bool,
    pack_json: &Value,
    count_sql: &str,
    stale_sql: &str,
    update_sql: &str,
) -> Result<(i64, i64), String> {
    if dry {
        let chg: i64 = sqlx::query_scalar(count_sql)
            .bind(pack_json)
            .fetch_one(pool)
            .await
            .map_err(|e| format!("건수 조회 오류: {e}"))?;
        let skp: i64 = sqlx::query_scalar(stale_sql)
            .bind(pack_json)
            .fetch_one(pool)
            .await
            .map_err(|e| format!("건너뜀 조회 오류: {e}"))?;
        return Ok((chg, skp));
    }

    let mut tx = pool
        .begin()
        .await
        .map_err(|e| format!("트랜잭션 시작 오류: {e}"))?;
    let res = sqlx::query(update_sql)
        .bind(pack_json)
        .execute(&mut *tx)
        .await
        .map_err(|e| format!("색인 UPDATE 오류: {e}"))?;
    tx.commit()
        .await
        .map_err(|e| format!("트랜잭션 커밋 오류: {e}"))?;
    let chg = res.rows_affected() as i64;
    let skp: i64 = sqlx::query_scalar(stale_sql)
        .bind(pack_json)
        .fetch_one(pool)
        .await
        .map_err(|e| format!("건너뜀 조회 오류: {e}"))?;
    Ok((chg, skp))
}

pub async fn cmd_backfill_search(args: &[String]) -> i32 {
    let dry = has_flag(args, "dry-run");
    let only = option_val(args, "only").unwrap_or("all");
    if !matches!(only, "all" | "pages" | "comments") {
        eprintln!("[사용법 오류] --only 는 pages · comments");
        return EXIT_BAD_USAGE;
    }
    let explicit_env = option_val(args, "env-file").map(Path::new);

    let (_, db) = match load_db_and_config(explicit_env).await {
        Ok(res) => res,
        Err(e) => {
            eprintln!("[실패] {e}");
            return EXIT_FAIL;
        }
    };

    let mut out: Vec<(&'static str, i64, i64, i64)> = Vec::new();

    if only == "all" || only == "pages" {
        let sig = "md5(p.title || E'\\x01' || p.plain_text || E'\\x01' || coalesce((SELECT string_agg(t.tag, E'\\x01' ORDER BY t.tag_norm) FROM community.page_tags t WHERE t.page_id = p.id), ''))";
        let select_sql = format!(
            "SELECT p.id, p.title, p.plain_text, \
                    coalesce((SELECT json_agg(t.tag ORDER BY t.tag_norm) FROM community.page_tags t WHERE t.page_id = p.id), '[]'::json) AS tags, \
                    {sig} AS sig, md5(coalesce(p.search_tsv::text, '')) AS vsig \
               FROM community.pages p \
              WHERE p.id > $1 \
              ORDER BY p.id \
              LIMIT $2"
        );
        let count_sql = format!(
            "SELECT count(*) FROM community.pages p \
               JOIN jsonb_to_recordset($1) AS v(id bigint, sig text, vsig text, t text) ON v.id = p.id \
              WHERE {sig} = v.sig \
                AND p.search_tsv IS DISTINCT FROM strip(to_tsvector('simple', v.t))"
        );
        let stale_sql = format!(
            "SELECT count(*) FROM community.pages p \
               JOIN jsonb_to_recordset($1) AS v(id bigint, sig text, vsig text, t text) ON v.id = p.id \
              WHERE {sig} <> v.sig"
        );
        let update_sql = format!(
            "UPDATE community.pages p \
                SET search_tsv = strip(to_tsvector('simple', v.t)) \
               FROM jsonb_to_recordset($1) AS v(id bigint, sig text, vsig text, t text) \
              WHERE p.id = v.id \
                AND {sig} = v.sig \
                AND md5(coalesce(p.search_tsv::text, '')) = v.vsig \
                AND p.search_tsv IS DISTINCT FROM strip(to_tsvector('simple', v.t))"
        );

        let mut seen = 0i64;
        let mut changed = 0i64;
        let mut skipped = 0i64;
        let mut after = 0i64;

        loop {
            let rows: Vec<PageBackfillRow> = match sqlx::query_as(&select_sql)
                .bind(after)
                .bind(QF2_BATCH)
                .fetch_all(db.pool())
                .await
            {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("[실패] pages 조회 오류: {e}");
                    return EXIT_FAIL;
                }
            };
            if rows.is_empty() {
                break;
            }
            let mut pack = Vec::with_capacity(rows.len());
            for r in &rows {
                let tags_owned: Vec<String> = r
                    .tags
                    .as_array()
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|v| v.as_str().map(str::to_string))
                            .collect()
                    })
                    .unwrap_or_default();
                let mut parts: Vec<&str> = Vec::with_capacity(2 + tags_owned.len());
                parts.push(&r.title);
                for t in &tags_owned {
                    parts.push(t.as_str());
                }
                parts.push(&r.plain_text);
                let (t, _) = index_text(&parts);
                pack.push(json!({
                    "id": r.id,
                    "sig": r.sig,
                    "vsig": r.vsig,
                    "t": t,
                }));
                after = r.id;
            }
            seen += rows.len() as i64;
            let pack_json = Value::Array(pack);
            match run_search_backfill_batch(
                db.pool(),
                dry,
                &pack_json,
                &count_sql,
                &stale_sql,
                &update_sql,
            )
            .await
            {
                Ok((c, s)) => {
                    changed += c;
                    skipped += s;
                }
                Err(e) => {
                    eprintln!("[실패] {e}");
                    return EXIT_FAIL;
                }
            }
        }
        out.push(("pages", seen, changed, skipped));
    }

    if only == "all" || only == "comments" {
        let sig = "md5(c.body)";
        let select_sql = format!(
            "SELECT c.id, c.body, {sig} AS sig, md5(coalesce(c.search_tsv::text, '')) AS vsig \
               FROM community.comments c \
              WHERE c.id > $1 \
              ORDER BY c.id \
              LIMIT $2"
        );
        let count_sql = format!(
            "SELECT count(*) FROM community.comments c \
               JOIN jsonb_to_recordset($1) AS v(id bigint, sig text, vsig text, t text) ON v.id = c.id \
              WHERE {sig} = v.sig \
                AND c.search_tsv IS DISTINCT FROM strip(to_tsvector('simple', v.t))"
        );
        let stale_sql = format!(
            "SELECT count(*) FROM community.comments c \
               JOIN jsonb_to_recordset($1) AS v(id bigint, sig text, vsig text, t text) ON v.id = c.id \
              WHERE {sig} <> v.sig"
        );
        let update_sql = format!(
            "UPDATE community.comments c \
                SET search_tsv = strip(to_tsvector('simple', v.t)) \
               FROM jsonb_to_recordset($1) AS v(id bigint, sig text, vsig text, t text) \
              WHERE c.id = v.id \
                AND {sig} = v.sig \
                AND md5(coalesce(c.search_tsv::text, '')) = v.vsig \
                AND c.search_tsv IS DISTINCT FROM strip(to_tsvector('simple', v.t))"
        );

        let mut seen = 0i64;
        let mut changed = 0i64;
        let mut skipped = 0i64;
        let mut after = 0i64;

        loop {
            let rows: Vec<CommentBackfillRow> = match sqlx::query_as(&select_sql)
                .bind(after)
                .bind(QF2_BATCH)
                .fetch_all(db.pool())
                .await
            {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("[실패] comments 조회 오류: {e}");
                    return EXIT_FAIL;
                }
            };
            if rows.is_empty() {
                break;
            }
            let mut pack = Vec::with_capacity(rows.len());
            for r in &rows {
                let (t, _) = index_text(&[&r.body]);
                pack.push(json!({
                    "id": r.id,
                    "sig": r.sig,
                    "vsig": r.vsig,
                    "t": t,
                }));
                after = r.id;
            }
            seen += rows.len() as i64;
            let pack_json = Value::Array(pack);
            match run_search_backfill_batch(
                db.pool(),
                dry,
                &pack_json,
                &count_sql,
                &stale_sql,
                &update_sql,
            )
            .await
            {
                Ok((c, s)) => {
                    changed += c;
                    skipped += s;
                }
                Err(e) => {
                    eprintln!("[실패] {e}");
                    return EXIT_FAIL;
                }
            }
        }
        out.push(("comments", seen, changed, skipped));
    }

    for (what, seen, changed, skipped) in out {
        println!(
            "{}{}: 본 {} · {} {} · 건너뜀 {}",
            if dry { "[dry] " } else { "" },
            what,
            seen,
            if dry { "바꿀" } else { "바꾼" },
            changed,
            skipped
        );
    }
    EXIT_OK
}

// ─── 9. `cmd_backfill_files` (`scripts/qf2b_backfill_files.php`) ─────────────

#[derive(sqlx::FromRow)]
struct FileBackfillRow {
    id: i64,
    original_name: String,
    description: String,
    sig: String,
    vsig: String,
}

pub async fn cmd_backfill_files(args: &[String]) -> i32 {
    let explicit_env = option_val(args, "env-file").map(Path::new);
    let dry = has_flag(args, "dry-run");
    let mut i = 0usize;
    while i < args.len() {
        if args[i] == "--env-file" {
            i += 2;
            continue;
        }
        if args[i].starts_with("--env-file=") || args[i] == "--dry-run" {
            i += 1;
            continue;
        }
        eprintln!("[사용법 오류] 인자는 --dry-run 하나뿐");
        return EXIT_BAD_USAGE;
    }

    let (_, db) = match load_db_and_config(explicit_env).await {
        Ok(res) => res,
        Err(e) => {
            eprintln!("[실패] {e}");
            return EXIT_FAIL;
        }
    };

    let sig = "md5(f.original_name || E'\\x01' || f.description)";
    let select_sql = format!(
        "SELECT f.id, f.original_name, f.description, {sig} AS sig, md5(coalesce(f.search_tsv::text, '')) AS vsig \
           FROM files f \
          WHERE f.id > $1 \
          ORDER BY f.id \
          LIMIT $2"
    );
    let count_sql = format!(
        "SELECT count(*) FROM files f \
           JOIN jsonb_to_recordset($1) AS v(id bigint, sig text, vsig text, t text) ON v.id = f.id \
          WHERE {sig} = v.sig \
            AND f.search_tsv IS DISTINCT FROM strip(to_tsvector('simple', v.t))"
    );
    let stale_sql = format!(
        "SELECT count(*) FROM files f \
           JOIN jsonb_to_recordset($1) AS v(id bigint, sig text, vsig text, t text) ON v.id = f.id \
          WHERE {sig} <> v.sig"
    );
    let update_sql = format!(
        "UPDATE files f \
            SET search_tsv = strip(to_tsvector('simple', v.t)) \
           FROM jsonb_to_recordset($1) AS v(id bigint, sig text, vsig text, t text) \
          WHERE f.id = v.id \
            AND {sig} = v.sig \
            AND md5(coalesce(f.search_tsv::text, '')) = v.vsig \
            AND f.search_tsv IS DISTINCT FROM strip(to_tsvector('simple', v.t))"
    );

    let mut seen = 0i64;
    let mut changed = 0i64;
    let mut skipped = 0i64;
    let mut after = 0i64;

    loop {
        let rows: Vec<FileBackfillRow> = match sqlx::query_as(&select_sql)
            .bind(after)
            .bind(QF2_BATCH)
            .fetch_all(db.pool())
            .await
        {
            Ok(r) => r,
            Err(e) => {
                eprintln!("[실패] files 조회 오류: {e}");
                return EXIT_FAIL;
            }
        };
        if rows.is_empty() {
            break;
        }
        let mut pack = Vec::with_capacity(rows.len());
        for r in &rows {
            let (t, _) = index_text_file(&[&r.original_name, &r.description]);
            pack.push(json!({
                "id": r.id,
                "sig": r.sig,
                "vsig": r.vsig,
                "t": t,
            }));
            after = r.id;
        }
        seen += rows.len() as i64;
        let pack_json = Value::Array(pack);
        match run_search_backfill_batch(
            db.pool(),
            dry,
            &pack_json,
            &count_sql,
            &stale_sql,
            &update_sql,
        )
        .await
        {
            Ok((c, s)) => {
                changed += c;
                skipped += s;
            }
            Err(e) => {
                eprintln!("[실패] {e}");
                return EXIT_FAIL;
            }
        }
    }

    println!(
        "{}files: 본 {} · {} {} · 건너뜀 {}",
        if dry { "[dry] " } else { "" },
        seen,
        if dry { "바꿀" } else { "바꾼" },
        changed,
        skipped
    );
    EXIT_OK
}

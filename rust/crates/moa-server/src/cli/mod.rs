pub mod alerts_ops;
pub mod audit_consistency;
pub mod migrate_moa_mini;
pub mod purge_workers;

use std::fs::OpenOptions;
use std::io::Write;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::Duration;

use chrono::FixedOffset;
use moa_core::AppConfig;
use moa_db::Database;
use rand::rngs::OsRng;
use rand::RngCore;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use sqlx::PgPool;

pub const EXIT_OK: i32 = 0;
pub const EXIT_FAIL: i32 = 1;
pub const EXIT_MISMATCH: i32 = 2;
pub const EXIT_BAD_USAGE: i32 = 3;

pub fn kst_offset() -> FixedOffset {
    FixedOffset::east_opt(9 * 3600).expect("valid +09:00 offset")
}

pub fn has_flag(args: &[String], name: &str) -> bool {
    let bare = name.trim_start_matches('-');
    let needle = format!("--{bare}");
    args.iter().any(|a| a == &needle)
}

pub fn option_val<'a>(args: &'a [String], name: &str) -> Option<&'a str> {
    let bare = name.trim_start_matches('-');
    let prefix = format!("--{bare}");
    let eq_prefix = format!("{prefix}=");
    for i in 0..args.len() {
        if args[i] == prefix {
            return args.get(i + 1).map(String::as_str);
        }
        if let Some(rest) = args[i].strip_prefix(&eq_prefix) {
            return Some(rest);
        }
    }
    None
}

pub fn resolve_env_path(explicit: Option<&Path>) -> Option<PathBuf> {
    if let Some(p) = explicit {
        if p.is_file() {
            return Some(p.to_path_buf());
        }
    }
    if let Ok(p) = std::env::var("MOA_ENV_FILE") {
        let pb = PathBuf::from(&p);
        if !p.is_empty() && pb.is_file() {
            return Some(pb);
        }
    }
    let candidates = [
        PathBuf::from("rust/.env"),
        PathBuf::from(".env"),
        PathBuf::from("/srv/moa/rust/.env"),
        PathBuf::from("/srv/moa/.env"),
        PathBuf::from("/var/www/qaredi/tbox-v2/rust/.env"),
        PathBuf::from("/var/www/qaredi/tbox-v2/.env"),
    ];
    for c in candidates {
        if c.is_file() {
            return Some(c);
        }
    }
    None
}

pub fn load_config(explicit_env: Option<&Path>) -> Result<AppConfig, String> {
    let path = resolve_env_path(explicit_env)
        .ok_or_else(|| ".env 설정 파일을 찾을 수 없습니다 (MOA_ENV_FILE 확인)".to_string())?;
    AppConfig::load_from_file(&path)
        .map_err(|e| format!("설정 파일({}) 로드 실패: {e}", path.display()))
}

pub fn load_env_var_raw(explicit_env: Option<&Path>, key: &str) -> Option<String> {
    if let Ok(v) = std::env::var(key) {
        if !v.is_empty() {
            return Some(v);
        }
    }
    let path = resolve_env_path(explicit_env)?;
    let raw = std::fs::read_to_string(path).ok()?;
    for line in raw.lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        let Some((k, v)) = t.split_once('=') else {
            continue;
        };
        if k.trim() != key {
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
        if !val.is_empty() {
            return Some(val.to_string());
        }
    }
    None
}

pub async fn load_db_and_config(explicit_env: Option<&Path>) -> Result<(AppConfig, Database), String> {
    let cfg = load_config(explicit_env)?;
    let db = Database::connect_lazy(&cfg)
        .map_err(|e| format!("DB 연결 풀 초기화 실패: {e}"))?;
    Ok((cfg, db))
}

pub async fn connect_pgpass(pgpass_path: &Path, expected_role: &str) -> Result<PgPool, String> {
    let raw = std::fs::read_to_string(pgpass_path)
        .map_err(|e| format!("{} 읽기 실패: {e}", pgpass_path.display()))?;
    for line in raw.lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        let parts: Vec<&str> = t.splitn(5, ':').collect();
        if parts.len() != 5 {
            continue;
        }
        if !expected_role.is_empty() && parts[3] != expected_role {
            continue;
        }
        let port: u16 = parts[1]
            .parse()
            .map_err(|_| format!("pgpass 포트 오류: {}", parts[1]))?;
        let opts = PgConnectOptions::new()
            .host(parts[0])
            .port(port)
            .database(parts[2])
            .username(parts[3])
            .password(parts[4]);
        let pool = PgPoolOptions::new()
            .max_connections(4)
            .acquire_timeout(Duration::from_secs(5))
            .connect_with(opts)
            .await
            .map_err(|e| format!("pgpass({expected_role}) 연결 실패: {e}"))?;
        return Ok(pool);
    }
    Err(format!(
        "{} 에서 역할 '{}' 항목을 찾지 못했습니다",
        pgpass_path.display(),
        expected_role
    ))
}

pub fn cli_quarantine_dir(cfg: &AppConfig) -> PathBuf {
    cfg.storage_dir
        .parent()
        .unwrap_or_else(|| Path::new("/"))
        .join("quarantine")
}

/// Atomic 0o600 write matching `cli_write_private` in `cli_bootstrap.php`.
pub fn cli_write_private(path: &Path, contents: &str) -> Result<(), String> {
    let dir = path
        .parent()
        .ok_or_else(|| format!("상태 디렉터리가 없습니다: {}", path.display()))?;
    if !dir.is_dir() {
        return Err(format!("상태 디렉터리가 없습니다: {}", dir.display()));
    }
    if let Ok(meta) = std::fs::symlink_metadata(path) {
        if meta.file_type().is_symlink() {
            return Err(format!(
                "상태 파일이 심볼릭 링크라 쓰지 않습니다: {}",
                path.display()
            ));
        }
    }
    let mut rnd = [0u8; 8];
    OsRng.fill_bytes(&mut rnd);
    let base = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("state");
    let tmp = dir.join(format!(".{}.{}.tmp", base, hex::encode(rnd)));

    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)
        .map_err(|e| format!("상태 파일 임시 생성 실패({}): {e}", path.display()))?;

    if let Err(e) = file.write_all(contents.as_bytes()).and_then(|_| file.flush()) {
        drop(file);
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("상태 파일 쓰기 실패({}): {e}", path.display()));
    }
    drop(file);

    let tmp_meta = std::fs::symlink_metadata(&tmp)
        .map_err(|_| format!("상태 임시 파일 확인 실패: {}", path.display()))?;
    if tmp_meta.file_type().is_symlink() || !tmp_meta.file_type().is_file() {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("상태 임시 파일 유형 오류: {}", path.display()));
    }
    if let Ok(meta) = std::fs::symlink_metadata(path) {
        if meta.file_type().is_symlink() {
            let _ = std::fs::remove_file(&tmp);
            return Err(format!(
                "상태 파일이 심볼릭 링크라 쓰지 않습니다: {}",
                path.display()
            ));
        }
    }
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("상태 파일 교체 실패({}): {e}", path.display())
    })?;
    let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    Ok(())
}

/// No-follow append matching `Audit::appendLineNoFollow` / `cli_append_line`.
pub fn cli_append_line(path: &Path, line: &str, mode: u32) -> Result<(), String> {
    let euid = nix_geteuid_from_proc();
    if let Ok(lmeta) = std::fs::symlink_metadata(path) {
        if lmeta.file_type().is_symlink() || !lmeta.file_type().is_file() || lmeta.nlink() != 1 {
            return Err(format!("안전하지 않은 로그 파일 대상: {}", path.display()));
        }
        if let Some(uid) = euid {
            if lmeta.uid() != uid {
                return Err(format!(
                    "로그 파일 소유자 불일치({} != {uid}): {}",
                    lmeta.uid(),
                    path.display()
                ));
            }
        }
        let mut f = OpenOptions::new()
            .write(true)
            .append(true)
            .custom_flags(libc_o_nofollow())
            .open(path)
            .map_err(|e| format!("로그 열기 실패({}): {e}", path.display()))?;
        let fmeta = f
            .metadata()
            .map_err(|e| format!("로그 stat 실패({}): {e}", path.display()))?;
        if fmeta.dev() != lmeta.dev() || fmeta.ino() != lmeta.ino() {
            return Err(format!("로그 파일 inode 불일치: {}", path.display()));
        }
        f.write_all(line.as_bytes())
            .and_then(|_| f.flush())
            .map_err(|e| format!("로그 쓰기 실패({}): {e}", path.display()))?;
        return Ok(());
    }

    let mut f = OpenOptions::new()
        .write(true)
        .create_new(true)
        .custom_flags(libc_o_nofollow())
        .mode(mode)
        .open(path)
        .map_err(|e| format!("로그 생성 실패({}): {e}", path.display()))?;
    f.write_all(line.as_bytes())
        .and_then(|_| f.flush())
        .map_err(|e| format!("로그 쓰기 실패({}): {e}", path.display()))?;
    let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode));
    Ok(())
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

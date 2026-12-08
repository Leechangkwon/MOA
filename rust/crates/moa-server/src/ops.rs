//! 서버 운영 · 워치독 엔진 (Phase 3.5).
//!
//! 원칙
//! - `moa-server` 프로세스 권한을 올리지 않는다(`NoNewPrivileges=true` 유지).
//! - 수집기·워치독이 기록한 스냅샷(`OPS_DATA_DIR`)을 읽기 전용으로 불러오거나,
//!   미설정 시 `synthetic` 데모 데이터로 동작한다.
//! - 허용 목록(`OPS_ACTIONS`) 밖의 명령·임의 셸 문자열은 받지 않는다.
//! - `OPS_DATA_DIR` 안의 심볼릭 링크·경로 탈출(`..`)·4 MiB 초과 파일은 거부한다.

use std::collections::{HashMap, HashSet};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;

use chrono::{DateTime, Duration, FixedOffset, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use uuid::Uuid;

pub const MAX_OPS_FILE_BYTES: u64 = 4 * 1024 * 1024;
pub const MAX_MEMORY_JOBS: usize = 100;
pub const MAX_WATCHDOG_EVENTS: usize = 500;
pub const MAX_JOB_OUTPUT_CHARS: usize = 8000;

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
pub struct OpsActionSpec {
    pub id: &'static str,
    pub group: &'static str,
    pub label: &'static str,
    pub danger: &'static str,
    pub target_kind: Option<&'static str>,
    pub requires_totp: bool,
    pub desc: &'static str,
}

pub const OPS_ACTIONS: &[OpsActionSpec] = &[
    OpsActionSpec {
        id: "health_check",
        group: "watchdog",
        label: "즉시 상태 점검",
        danger: "low",
        target_kind: None,
        requires_totp: false,
        desc: "대상 서버의 서비스·트래픽·연결 상태를 즉시 다시 점검합니다.",
    },
    OpsActionSpec {
        id: "disk_usage",
        group: "maint",
        label: "큰 폴더 찾기",
        danger: "low",
        target_kind: None,
        requires_totp: false,
        desc: "디스크를 많이 차지하는 상위 폴더를 조회합니다. 파일을 삭제하지 않습니다.",
    },
    OpsActionSpec {
        id: "docker_prune",
        group: "maint",
        label: "도커 미사용 이미지 정리",
        danger: "medium",
        target_kind: None,
        requires_totp: false,
        desc: "중지된 컨테이너와 쓰지 않는 이미지·빌드 캐시를 정리합니다.",
    },
    OpsActionSpec {
        id: "security_update",
        group: "maint",
        label: "보안 업데이트 설치",
        danger: "high",
        target_kind: None,
        requires_totp: true,
        desc: "Ubuntu 보안 채널 업데이트를 설치합니다. 실행 전 사유와 OTP 확인이 필요합니다.",
    },
    OpsActionSpec {
        id: "service_restart",
        group: "service",
        label: "서비스 재시작",
        danger: "medium",
        target_kind: Some("unit"),
        requires_totp: false,
        desc: "선택한 systemd 서비스 유닛을 재시작합니다. 잠시 응답이 끊길 수 있습니다.",
    },
    OpsActionSpec {
        id: "container_restart",
        group: "container",
        label: "컨테이너 재시작",
        danger: "medium",
        target_kind: Some("container"),
        requires_totp: false,
        desc: "선택한 도커 컨테이너를 재시작합니다.",
    },
    OpsActionSpec {
        id: "container_start",
        group: "container",
        label: "컨테이너 시작",
        danger: "low",
        target_kind: Some("container"),
        requires_totp: false,
        desc: "중지된 도커 컨테이너를 시작합니다.",
    },
    OpsActionSpec {
        id: "container_stop",
        group: "container",
        label: "컨테이너 중지",
        danger: "high",
        target_kind: Some("container"),
        requires_totp: true,
        desc: "선택한 도커 컨테이너를 멈춥니다. 다시 시작할 때까지 서비스가 중단됩니다.",
    },
    OpsActionSpec {
        id: "entry_close",
        group: "security",
        label: "인터넷 입구 닫기",
        danger: "high",
        target_kind: Some("container"),
        requires_totp: true,
        desc: "Cloudflare 터널 컨테이너를 중지해 외부 인터넷 진입을 즉시 차단합니다.",
    },
    OpsActionSpec {
        id: "entry_open",
        group: "security",
        label: "인터넷 입구 다시 열기",
        danger: "medium",
        target_kind: Some("container"),
        requires_totp: false,
        desc: "중지된 Cloudflare 터널 컨테이너를 다시 시작합니다.",
    },
    OpsActionSpec {
        id: "tailscale_restart",
        group: "watchdog",
        label: "Tailscale 재연결",
        danger: "medium",
        target_kind: None,
        requires_totp: false,
        desc: "사내망 VPN(tailscaled)을 재시작해 연결을 복구합니다.",
    },
    OpsActionSpec {
        id: "reboot",
        group: "maint",
        label: "서버 재부팅",
        danger: "high",
        target_kind: None,
        requires_totp: true,
        desc: "서버를 재부팅합니다. 1~2분간 모든 서비스가 중단되므로 점검 시간에 실행하세요.",
    },
];

pub fn find_action(id: &str) -> Option<&'static OpsActionSpec> {
    OPS_ACTIONS.iter().find(|spec| spec.id == id)
}

pub fn is_valid_server_id(s: &str) -> bool {
    let bytes = s.as_bytes();
    (1..=40).contains(&bytes.len())
        && (bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit())
        && bytes
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-'))
}

pub fn is_valid_target_name(s: &str) -> bool {
    let bytes = s.as_bytes();
    (1..=64).contains(&bytes.len())
        && !s.contains("..")
        && (bytes[0].is_ascii_alphanumeric())
        && bytes.iter().all(|b| {
            b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'@' | b'-')
        })
}

pub fn is_valid_check_id(s: &str) -> bool {
    let bytes = s.as_bytes();
    (1..=80).contains(&bytes.len())
        && !s.contains("..")
        && bytes[0].is_ascii_alphanumeric()
        && bytes.iter().all(|b| {
            b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b':' | b'-')
        })
}

pub fn sanitize_text(raw: &str, max_chars: usize) -> String {
    let cleaned: String = raw
        .chars()
        .filter(|&c| c == '\n' || c == '\t' || (!c.is_control() && c != '\u{7F}'))
        .collect();
    let trimmed = cleaned.trim();
    let mut out = String::new();
    for (idx, ch) in trimmed.chars().enumerate() {
        if idx >= max_chars {
            break;
        }
        out.push(ch);
    }
    out
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ServerContainer {
    pub name: String,
    #[serde(default)]
    pub image: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub health: String,
    #[serde(default)]
    pub ports: Vec<String>,
    #[serde(default)]
    pub is_tunnel: bool,
    #[serde(default)]
    pub cpu_pct: Option<f64>,
    #[serde(default)]
    pub mem_mb: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ServerUnit {
    pub name: String,
    #[serde(default)]
    pub active_state: String,
    #[serde(default)]
    pub sub_state: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub failed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ExposureItem {
    #[serde(default)]
    pub via: String,
    #[serde(default)]
    pub public_url: String,
    #[serde(default)]
    pub target: String,
    #[serde(default)]
    pub running: bool,
    #[serde(default)]
    pub container: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct MetricPoint {
    pub ts: String,
    pub cpu_pct: f64,
    pub mem_pct: f64,
    #[serde(default)]
    pub disk_pct: f64,
    #[serde(default)]
    pub load_1m: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ServerSummary {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub host: String,
    #[serde(default)]
    pub role: String,
    #[serde(default)]
    pub memo: String,
    #[serde(default)]
    pub online: bool,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub collected_at: String,
    #[serde(default)]
    pub uptime_sec: u64,
    #[serde(default)]
    pub cpu_pct: f64,
    #[serde(default)]
    pub mem_pct: f64,
    #[serde(default)]
    pub mem_used_mb: f64,
    #[serde(default)]
    pub mem_total_mb: f64,
    #[serde(default)]
    pub disk_pct: f64,
    #[serde(default)]
    pub disk_used_gb: f64,
    #[serde(default)]
    pub disk_total_gb: f64,
    #[serde(default)]
    pub swap_pct: f64,
    #[serde(default)]
    pub load_1m: f64,
    #[serde(default)]
    pub updates_total: usize,
    #[serde(default)]
    pub updates_security: usize,
    #[serde(default)]
    pub reboot_required: bool,
    #[serde(default)]
    pub ssh_fail_24h: usize,
    #[serde(default)]
    pub failed_units: usize,
    #[serde(default)]
    pub tailscale_online: bool,
    #[serde(default)]
    pub tailscale_ip: String,
    #[serde(default)]
    pub containers_running: usize,
    #[serde(default)]
    pub containers_total: usize,
    #[serde(default)]
    pub alerts_crit: usize,
    #[serde(default)]
    pub alerts_warn: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ServerDetail {
    pub summary: ServerSummary,
    #[serde(default)]
    pub os_name: String,
    #[serde(default)]
    pub kernel: String,
    #[serde(default)]
    pub cpu_model: String,
    #[serde(default)]
    pub containers: Vec<ServerContainer>,
    #[serde(default)]
    pub units: Vec<ServerUnit>,
    #[serde(default)]
    pub exposure: Vec<ExposureItem>,
    #[serde(default)]
    pub open_ports: Vec<String>,
    #[serde(default)]
    pub history: Vec<MetricPoint>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OpsAlert {
    pub id: String,
    pub server_id: String,
    pub server_name: String,
    pub level: String,
    pub code: String,
    pub title: String,
    pub detail: String,
    pub guide: String,
    pub tab: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SecurityCheck {
    pub id: String,
    #[serde(default)]
    pub server_id: String,
    #[serde(default)]
    pub category: String,
    #[serde(default)]
    pub severity: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub detail: String,
    #[serde(default)]
    pub guide: String,
    #[serde(default)]
    pub acked: bool,
    #[serde(default)]
    pub ack_note: Option<String>,
    #[serde(default)]
    pub ack_by: Option<String>,
    #[serde(default)]
    pub ack_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SecurityAckRecord {
    pub acked: bool,
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default)]
    pub actor: Option<String>,
    #[serde(default)]
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct SecuritySummary {
    pub total: usize,
    pub crit: usize,
    pub warn: usize,
    pub info: usize,
    pub ok: usize,
    pub acked: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct SecurityReport {
    pub data_mode: String,
    pub collected_at: String,
    pub summary: SecuritySummary,
    pub checks: Vec<SecurityCheck>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct WatchdogTargetStatus {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub uptime_sec: u64,
    #[serde(default)]
    pub consecutive_fails: u32,
    #[serde(default)]
    pub last_check_at: String,
    #[serde(default)]
    pub last_recovery_at: Option<String>,
    #[serde(default)]
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WatchdogEvent {
    pub event_id: Uuid,
    pub timestamp: String,
    pub event_type: String,
    pub severity: String,
    pub source: String,
    pub target: String,
    pub title: String,
    pub detail: String,
    #[serde(default)]
    pub recovery_action: Option<String>,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct WatchdogReport {
    pub data_mode: String,
    pub updated_at: String,
    pub unread_count: usize,
    pub targets: Vec<WatchdogTargetStatus>,
    pub events: Vec<WatchdogEvent>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OpsJob {
    pub job_id: Uuid,
    pub action_id: String,
    pub label: String,
    pub server_id: String,
    #[serde(default)]
    pub target: Option<String>,
    pub reason_text: String,
    pub actor: String,
    pub status: String,
    #[serde(default)]
    pub exit_code: Option<i32>,
    #[serde(default)]
    pub output: String,
    pub created_at: String,
    #[serde(default)]
    pub finished_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct OverviewSummary {
    pub servers_total: usize,
    pub servers_online: usize,
    pub alerts_crit: usize,
    pub alerts_warn: usize,
    pub containers_running: usize,
    pub containers_total: usize,
    pub security_open: usize,
    pub watchdog_down: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct OpsOverview {
    pub data_mode: String,
    pub generated_at: String,
    pub summary: OverviewSummary,
    pub alerts: Vec<OpsAlert>,
    pub servers: Vec<ServerDetail>,
    pub actions: &'static [OpsActionSpec],
    pub security_summary: SecuritySummary,
    pub watchdog: WatchdogReport,
    pub unread_watchdog: usize,
    pub recent_jobs: Vec<OpsJob>,
}

#[derive(Debug, Clone)]
pub struct ActionRequest {
    pub server_id: String,
    pub action_id: String,
    pub target: Option<String>,
    pub reason_text: String,
    pub actor: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WatchdogEventInput {
    pub event_id: Uuid,
    pub event_type: String,
    pub severity: String,
    pub source: String,
    pub target: String,
    pub title: String,
    #[serde(default)]
    pub detail: String,
    #[serde(default)]
    pub recovery_action: Option<String>,
    #[serde(default)]
    pub timestamp: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct WatchdogIngestResult {
    pub event_id: Uuid,
    pub deduplicated: bool,
    pub data_mode: String,
    pub alerts_log_written: bool,
    pub stored_event: WatchdogEvent,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpsActionError {
    BadRequest(&'static str),
    NotFound(&'static str),
    Storage(&'static str),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpsIngestError {
    BadRequest(&'static str),
    Storage(&'static str),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpsFsError {
    InvalidPath,
    SymlinkRejected,
    TooLarge,
    Io,
}

#[derive(Debug, Default)]
struct OpsMemoryState {
    jobs: Vec<OpsJob>,
    security_acks: HashMap<String, SecurityAckRecord>,
    watchdog_events: Vec<WatchdogEvent>,
    watchdog_seen_ids: HashSet<Uuid>,
    watchdog_targets: Vec<WatchdogTargetStatus>,
    watchdog_read_by_user: HashMap<i64, String>,
    seeded: bool,
}

#[derive(Debug, Default)]
pub struct OpsStore {
    inner: Mutex<OpsMemoryState>,
}

impl OpsStore {
    pub fn new() -> Self {
        Self::default()
    }
}

#[derive(Debug, Clone, Deserialize, Default)]
struct SnapshotFile {
    #[serde(default)]
    generated_at: String,
    #[serde(default)]
    servers: Vec<ServerDetail>,
}

#[derive(Debug, Clone, Deserialize, Default)]
struct SecurityFile {
    #[serde(default)]
    collected_at: String,
    #[serde(default)]
    checks: Vec<SecurityCheck>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct WatchdogFile {
    #[serde(default)]
    updated_at: String,
    #[serde(default)]
    targets: Vec<WatchdogTargetStatus>,
}

fn kst_now_rfc3339() -> String {
    let kst = FixedOffset::east_opt(9 * 3600).expect("valid KST offset");
    Utc::now().with_timezone(&kst).to_rfc3339()
}

fn format_offset_min_ago(mins: i64) -> String {
    let kst = FixedOffset::east_opt(9 * 3600).expect("valid KST offset");
    (Utc::now() - Duration::minutes(mins))
        .with_timezone(&kst)
        .to_rfc3339()
}

fn parse_rel_components(rel_path: &str) -> Result<Vec<&str>, OpsFsError> {
    if rel_path.is_empty() || rel_path.starts_with('/') || rel_path.contains('\\') {
        return Err(OpsFsError::InvalidPath);
    }
    let mut parts = Vec::new();
    for seg in rel_path.split('/') {
        if seg.is_empty() || seg == "." || seg == ".." {
            return Err(OpsFsError::InvalidPath);
        }
        parts.push(seg);
    }
    if parts.is_empty() {
        return Err(OpsFsError::InvalidPath);
    }
    Ok(parts)
}

fn ensure_no_symlink_chain(root: &Path, parts: &[&str], check_leaf: bool) -> Result<PathBuf, OpsFsError> {
    let root_meta = match fs::symlink_metadata(root) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(OpsFsError::Io),
        Err(_) => return Err(OpsFsError::Io),
    };
    if root_meta.file_type().is_symlink() || !root_meta.is_dir() {
        return Err(OpsFsError::SymlinkRejected);
    }
    let mut cur = root.to_path_buf();
    for (idx, part) in parts.iter().enumerate() {
        cur.push(part);
        let is_last = idx + 1 == parts.len();
        if is_last && !check_leaf {
            if let Ok(meta) = fs::symlink_metadata(&cur) {
                if meta.file_type().is_symlink() {
                    return Err(OpsFsError::SymlinkRejected);
                }
            }
            continue;
        }
        match fs::symlink_metadata(&cur) {
            Ok(meta) => {
                if meta.file_type().is_symlink() {
                    return Err(OpsFsError::SymlinkRejected);
                }
                if !is_last && !meta.is_dir() {
                    return Err(OpsFsError::InvalidPath);
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                if is_last {
                    return Ok(cur);
                }
                return Err(OpsFsError::Io);
            }
            Err(_) => return Err(OpsFsError::Io),
        }
    }
    Ok(cur)
}

pub fn safe_read_capped(root: &Path, rel_path: &str) -> Result<Option<Vec<u8>>, OpsFsError> {
    let parts = parse_rel_components(rel_path)?;
    let root_meta = match fs::symlink_metadata(root) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(OpsFsError::Io),
    };
    if root_meta.file_type().is_symlink() || !root_meta.is_dir() {
        return Err(OpsFsError::SymlinkRejected);
    }

    let mut cur = root.to_path_buf();
    for (idx, seg) in parts.iter().enumerate() {
        cur.push(seg);
        let is_last = idx + 1 == parts.len();
        match fs::symlink_metadata(&cur) {
            Ok(meta) => {
                if meta.file_type().is_symlink() {
                    return Err(OpsFsError::SymlinkRejected);
                }
                if is_last {
                    if !meta.is_file() {
                        return Err(OpsFsError::InvalidPath);
                    }
                    if meta.len() > MAX_OPS_FILE_BYTES {
                        return Err(OpsFsError::TooLarge);
                    }
                } else if !meta.is_dir() {
                    return Err(OpsFsError::InvalidPath);
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err(OpsFsError::Io),
        }
    }

    let canon_root = fs::canonicalize(root).map_err(|_| OpsFsError::Io)?;
    let canon_target = fs::canonicalize(&cur).map_err(|_| OpsFsError::Io)?;
    if !canon_target.starts_with(&canon_root) {
        return Err(OpsFsError::SymlinkRejected);
    }
    let bytes = fs::read(&canon_target).map_err(|_| OpsFsError::Io)?;
    if bytes.len() as u64 > MAX_OPS_FILE_BYTES {
        return Err(OpsFsError::TooLarge);
    }
    Ok(Some(bytes))
}

pub fn safe_write_atomic(root: &Path, rel_path: &str, bytes: &[u8]) -> Result<(), OpsFsError> {
    if bytes.len() as u64 > MAX_OPS_FILE_BYTES {
        return Err(OpsFsError::TooLarge);
    }
    let parts = parse_rel_components(rel_path)?;
    if !root.exists() {
        fs::create_dir_all(root).map_err(|_| OpsFsError::Io)?;
    }
    let root_meta = fs::symlink_metadata(root).map_err(|_| OpsFsError::Io)?;
    if root_meta.file_type().is_symlink() || !root_meta.is_dir() {
        return Err(OpsFsError::SymlinkRejected);
    }

    let mut cur = root.to_path_buf();
    for seg in &parts[..parts.len() - 1] {
        cur.push(seg);
        match fs::symlink_metadata(&cur) {
            Ok(meta) => {
                if meta.file_type().is_symlink() {
                    return Err(OpsFsError::SymlinkRejected);
                }
                if !meta.is_dir() {
                    return Err(OpsFsError::InvalidPath);
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                fs::create_dir(&cur).map_err(|_| OpsFsError::Io)?;
            }
            Err(_) => return Err(OpsFsError::Io),
        }
    }

    let leaf_name = parts[parts.len() - 1];
    let target = cur.join(leaf_name);
    if let Ok(meta) = fs::symlink_metadata(&target) {
        if meta.file_type().is_symlink() || meta.is_dir() {
            return Err(OpsFsError::SymlinkRejected);
        }
    }

    let canon_root = fs::canonicalize(root).map_err(|_| OpsFsError::Io)?;
    let canon_parent = fs::canonicalize(&cur).map_err(|_| OpsFsError::Io)?;
    if !canon_parent.starts_with(&canon_root) {
        return Err(OpsFsError::SymlinkRejected);
    }

    let tmp_path = canon_parent.join(format!(".{leaf_name}.tmp-{}", Uuid::new_v4()));
    let write_res = (|| -> std::io::Result<()> {
        let mut f = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&tmp_path)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        fs::rename(&tmp_path, canon_parent.join(leaf_name))?;
        Ok(())
    })();
    if write_res.is_err() {
        let _ = fs::remove_file(&tmp_path);
        return Err(OpsFsError::Io);
    }
    Ok(())
}

fn safe_append_line(root: &Path, rel_path: &str, line: &str) -> Result<(), OpsFsError> {
    let parts = parse_rel_components(rel_path)?;
    if !root.exists() {
        fs::create_dir_all(root).map_err(|_| OpsFsError::Io)?;
    }
    let _ = ensure_no_symlink_chain(root, &parts, false)?;
    let target = root.join(rel_path);
    if let Ok(meta) = fs::symlink_metadata(&target) {
        if meta.file_type().is_symlink() || meta.is_dir() {
            return Err(OpsFsError::SymlinkRejected);
        }
    }
    let canon_root = fs::canonicalize(root).map_err(|_| OpsFsError::Io)?;
    let parent = target.parent().ok_or(OpsFsError::InvalidPath)?;
    let canon_parent = fs::canonicalize(parent).map_err(|_| OpsFsError::Io)?;
    if !canon_parent.starts_with(&canon_root) {
        return Err(OpsFsError::SymlinkRejected);
    }
    let mut f = OpenOptions::new()
        .create(true)
        .append(true)
        .open(canon_parent.join(parts[parts.len() - 1]))
        .map_err(|_| OpsFsError::Io)?;
    writeln!(f, "{line}").map_err(|_| OpsFsError::Io)?;
    let _ = f.sync_data();
    Ok(())
}

pub fn append_alerts_log_line(audit_log_file: &Path, record: &Value) -> bool {
    let Some(parent) = audit_log_file.parent() else {
        return false;
    };
    if !parent.is_dir() {
        return false;
    }
    if fs::symlink_metadata(parent).is_ok_and(|m| m.file_type().is_symlink()) {
        return false;
    }
    let alerts_path = parent.join("alerts.log");
    if let Ok(meta) = fs::symlink_metadata(&alerts_path) {
        if meta.file_type().is_symlink() || !meta.is_file() {
            return false;
        }
    }
    let Ok(line) = serde_json::to_string(record) else {
        return false;
    };
    let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&alerts_path) else {
        return false;
    };
    if writeln!(f, "{line}").is_err() {
        return false;
    }
    let _ = f.sync_data();
    true
}

pub fn evaluate_server_alerts(summary: &ServerSummary, units: &[ServerUnit]) -> Vec<OpsAlert> {
    let mut out = Vec::new();
    let mut add = |level: &str, code: &str, title: String, detail: String, guide: &str, tab: &str| {
        out.push(OpsAlert {
            id: format!("{}:{}", summary.id, code),
            server_id: summary.id.clone(),
            server_name: summary.name.clone(),
            level: level.to_string(),
            code: code.to_string(),
            title,
            detail,
            guide: guide.to_string(),
            tab: tab.to_string(),
        });
    };

    if !summary.online {
        add(
            "crit",
            "offline",
            format!("{} 연결 끊김", summary.name),
            "수집기가 서버에서 응답을 받지 못했습니다.".to_string(),
            "서버 전원과 SSH·사내망(Tailscale) 연결 상태를 확인하고 워치독 복구 기록을 확인하세요.",
            "overview",
        );
        return out;
    }

    if summary.cpu_pct >= 95.0 {
        add(
            "crit",
            "cpu_crit",
            format!("{} CPU 매우 높음 ({:.1}%)", summary.name, summary.cpu_pct),
            "CPU 사용률이 95%를 넘었습니다.".to_string(),
            "상위 프로세스 또는 급증한 컨테이너를 점검하고 필요 시 서비스를 재시작하세요.",
            "servers",
        );
    } else if summary.cpu_pct >= 80.0 {
        add(
            "warn",
            "cpu_warn",
            format!("{} CPU 주의 ({:.1}%)", summary.name, summary.cpu_pct),
            "CPU 사용률이 80% 이상입니다.".to_string(),
            "부하가 지속되는지 추이 그래프를 확인하세요.",
            "servers",
        );
    }

    if summary.mem_pct >= 95.0 {
        add(
            "crit",
            "mem_crit",
            format!("{} 메모리 부족 ({:.1}%)", summary.name, summary.mem_pct),
            "사용 가능한 메모리가 거의 없습니다.".to_string(),
            "메모리 점유가 큰 서비스나 컨테이너를 확인하세요.",
            "servers",
        );
    } else if summary.mem_pct >= 85.0 {
        add(
            "warn",
            "mem_warn",
            format!("{} 메모리 주의 ({:.1}%)", summary.name, summary.mem_pct),
            "메모리 사용률이 85% 이상입니다.".to_string(),
            "추이 그래프에서 메모리 증가 추세를 확인하세요.",
            "servers",
        );
    }

    if summary.disk_pct >= 90.0 {
        add(
            "crit",
            "disk_crit",
            format!("{} 디스크 위험 ({:.1}%)", summary.name, summary.disk_pct),
            "루트 디스크 여유 공간이 10% 미만입니다.".to_string(),
            "「큰 폴더 찾기」 또는 「도커 미사용 이미지 정리」로 공간을 확보하세요.",
            "servers",
        );
    } else if summary.disk_pct >= 80.0 {
        add(
            "warn",
            "disk_warn",
            format!("{} 디스크 주의 ({:.1}%)", summary.name, summary.disk_pct),
            "디스크 사용률이 80%를 넘었습니다.".to_string(),
            "불필요한 로그·미사용 이미지를 정리할 시기입니다.",
            "servers",
        );
    }

    if summary.swap_pct >= 50.0 {
        add(
            "warn",
            "swap_warn",
            format!("{} 스왑 사용 높음 ({:.1}%)", summary.name, summary.swap_pct),
            "메모리 압박으로 스왑을 50% 이상 사용 중입니다.".to_string(),
            "실제 메모리 여유량을 확인하세요.",
            "servers",
        );
    }

    if summary.failed_units > 0 {
        let failed_names: Vec<&str> = units
            .iter()
            .filter(|u| u.failed)
            .map(|u| u.name.as_str())
            .take(5)
            .collect();
        let detail = if failed_names.is_empty() {
            format!("실패 상태의 systemd 유닛 {}개", summary.failed_units)
        } else {
            format!("실패 유닛: {}", failed_names.join(", "))
        };
        add(
            "crit",
            "failed_units",
            format!("{} 서비스 오류 ({}개)", summary.name, summary.failed_units),
            detail,
            "실패한 서비스를 확인하고 필요 시 재시작하세요.",
            "servers",
        );
    }

    if summary.updates_security > 0 {
        add(
            "warn",
            "updates_security",
            format!(
                "{} 보안 업데이트 대기 ({}건)",
                summary.name, summary.updates_security
            ),
            format!(
                "보안 업데이트 {}건(전체 {}건)이 대기 중입니다.",
                summary.updates_security, summary.updates_total
            ),
            "점검 시간에 「보안 업데이트 설치」를 실행하세요(OTP 필요).",
            "servers",
        );
    }

    if summary.reboot_required {
        add(
            "warn",
            "reboot_required",
            format!("{} 재부팅 필요", summary.name),
            "커널 또는 핵심 패키지 업데이트 후 재부팅이 필요합니다.".to_string(),
            "사용이 적은 시간에 「서버 재부팅」을 진행하세요.",
            "servers",
        );
    }

    if summary.ssh_fail_24h >= 20 {
        add(
            "warn",
            "ssh_fail",
            format!("{} SSH 로그인 실패 {}건", summary.name, summary.ssh_fail_24h),
            "최근 24시간 동안 SSH 인증 실패가 20회를 넘었습니다.".to_string(),
            "외부 SSH 포트가 닫혀 있는지 보안 탭에서 확인하세요.",
            "security",
        );
    }

    if !summary.tailscale_online {
        add(
            "warn",
            "tailscale_offline",
            format!("{} Tailscale 오프라인", summary.name),
            "사내망 VPN 연결이 끊겼습니다.".to_string(),
            "「Tailscale 재연결」을 실행하거나 워치독 로그를 확인하세요.",
            "watchdog",
        );
    }

    out
}

fn synthetic_servers() -> Vec<ServerDetail> {
    let now_str = kst_now_rfc3339();
    let history_points = |base_cpu: f64, base_mem: f64, base_disk: f64| -> Vec<MetricPoint> {
        (0..12)
            .rev()
            .map(|i| {
                let wave = ((i % 4) as f64) * 2.1;
                MetricPoint {
                    ts: format_offset_min_ago(i * 15),
                    cpu_pct: ((base_cpu + wave) * 10.0).round() / 10.0,
                    mem_pct: ((base_mem + wave * 0.4) * 10.0).round() / 10.0,
                    disk_pct: base_disk,
                    load_1m: ((0.35 + wave * 0.08) * 100.0).round() / 100.0,
                }
            })
            .collect()
    };

    let s1_summary = ServerSummary {
        id: "moa-app-demo".to_string(),
        name: "MOA 앱 서버 (데모)".to_string(),
        host: "192.0.2.10".to_string(),
        role: "app".to_string(),
        memo: "모아 본체(Rust) · ERP · PostgreSQL · Cloudflare 터널".to_string(),
        online: true,
        status: "ok".to_string(),
        collected_at: now_str.clone(),
        uptime_sec: 1_245_600,
        cpu_pct: 18.4,
        mem_pct: 52.1,
        mem_used_mb: 4168.0,
        mem_total_mb: 8000.0,
        disk_pct: 41.2,
        disk_used_gb: 32.9,
        disk_total_gb: 80.0,
        swap_pct: 4.0,
        load_1m: 0.42,
        updates_total: 4,
        updates_security: 0,
        reboot_required: false,
        ssh_fail_24h: 0,
        failed_units: 0,
        tailscale_online: true,
        tailscale_ip: "100.64.0.10".to_string(),
        containers_running: 2,
        containers_total: 2,
        alerts_crit: 0,
        alerts_warn: 0,
    };

    let s2_summary = ServerSummary {
        id: "fpa-node-demo".to_string(),
        name: "FPA 수집 노드 (데모)".to_string(),
        host: "192.0.2.12".to_string(),
        role: "fpa".to_string(),
        memo: "FP&A 드라이브 수집 · 배포 JSON 생성".to_string(),
        online: true,
        status: "warn".to_string(),
        collected_at: now_str.clone(),
        uptime_sec: 864_200,
        cpu_pct: 24.7,
        mem_pct: 61.8,
        mem_used_mb: 2472.0,
        mem_total_mb: 4000.0,
        disk_pct: 82.5,
        disk_used_gb: 49.5,
        disk_total_gb: 60.0,
        swap_pct: 8.5,
        load_1m: 0.68,
        updates_total: 7,
        updates_security: 2,
        reboot_required: false,
        ssh_fail_24h: 3,
        failed_units: 0,
        tailscale_online: true,
        tailscale_ip: "100.64.0.12".to_string(),
        containers_running: 2,
        containers_total: 2,
        alerts_crit: 0,
        alerts_warn: 2,
    };

    let s3_summary = ServerSummary {
        id: "backup-vault-demo".to_string(),
        name: "백업 보관 노드 (데모)".to_string(),
        host: "192.0.2.20".to_string(),
        role: "vault".to_string(),
        memo: "암호화 백업(restic) · 오프사이트 동기화".to_string(),
        online: true,
        status: "ok".to_string(),
        collected_at: now_str,
        uptime_sec: 2_592_100,
        cpu_pct: 9.2,
        mem_pct: 38.0,
        mem_used_mb: 1520.0,
        mem_total_mb: 4000.0,
        disk_pct: 58.4,
        disk_used_gb: 116.8,
        disk_total_gb: 200.0,
        swap_pct: 0.0,
        load_1m: 0.19,
        updates_total: 0,
        updates_security: 0,
        reboot_required: false,
        ssh_fail_24h: 0,
        failed_units: 0,
        tailscale_online: true,
        tailscale_ip: "100.64.0.20".to_string(),
        containers_running: 0,
        containers_total: 0,
        alerts_crit: 0,
        alerts_warn: 0,
    };

    vec![
        ServerDetail {
            summary: s1_summary,
            os_name: "Ubuntu 24.04.1 LTS (Synthetic)".to_string(),
            kernel: "6.8.0-demo-generic".to_string(),
            cpu_model: "Demo Virtual CPU x4".to_string(),
            containers: vec![
                ServerContainer {
                    name: "moa-cloudflared-demo".to_string(),
                    image: "cloudflare/cloudflared:2026.10.7".to_string(),
                    status: "Up 14 days (healthy)".to_string(),
                    state: "running".to_string(),
                    health: "healthy".to_string(),
                    ports: vec![],
                    is_tunnel: true,
                    cpu_pct: Some(0.8),
                    mem_mb: Some(48.0),
                },
                ServerContainer {
                    name: "moa-erp-worker-demo".to_string(),
                    image: "node:20-alpine".to_string(),
                    status: "Up 14 days".to_string(),
                    state: "running".to_string(),
                    health: "ok".to_string(),
                    ports: vec!["127.0.0.1:8781->8781/tcp".to_string()],
                    is_tunnel: false,
                    cpu_pct: Some(3.1),
                    mem_mb: Some(140.0),
                },
            ],
            units: vec![
                ServerUnit {
                    name: "moa-rust.service".to_string(),
                    active_state: "active".to_string(),
                    sub_state: "running".to_string(),
                    description: "MOA Rust Web Server".to_string(),
                    failed: false,
                },
                ServerUnit {
                    name: "postgresql.service".to_string(),
                    active_state: "active".to_string(),
                    sub_state: "running".to_string(),
                    description: "PostgreSQL Database".to_string(),
                    failed: false,
                },
                ServerUnit {
                    name: "rea-erp.service".to_string(),
                    active_state: "active".to_string(),
                    sub_state: "running".to_string(),
                    description: "Rea ERP Backend Service".to_string(),
                    failed: false,
                },
                ServerUnit {
                    name: "moa-watchdog.service".to_string(),
                    active_state: "active".to_string(),
                    sub_state: "running".to_string(),
                    description: "MOA Out-of-Band Watchdog".to_string(),
                    failed: false,
                },
            ],
            exposure: vec![ExposureItem {
                via: "Cloudflare Tunnel".to_string(),
                public_url: "https://moa.example.invalid".to_string(),
                target: "http://127.0.0.1:8080".to_string(),
                running: true,
                container: Some("moa-cloudflared-demo".to_string()),
            }],
            open_ports: vec![
                "127.0.0.1:8080 (moa-server)".to_string(),
                "127.0.0.1:5432 (postgresql)".to_string(),
                "127.0.0.1:8781 (rea-erp)".to_string(),
            ],
            history: history_points(16.0, 51.0, 41.2),
        },
        ServerDetail {
            summary: s2_summary,
            os_name: "Ubuntu 24.04.1 LTS (Synthetic)".to_string(),
            kernel: "6.8.0-demo-generic".to_string(),
            cpu_model: "Demo Virtual CPU x2".to_string(),
            containers: vec![
                ServerContainer {
                    name: "fpa-drive-collector-demo".to_string(),
                    image: "fpa-drive-collector:demo".to_string(),
                    status: "Up 10 days (healthy)".to_string(),
                    state: "running".to_string(),
                    health: "healthy".to_string(),
                    ports: vec![],
                    is_tunnel: false,
                    cpu_pct: Some(2.4),
                    mem_mb: Some(128.0),
                },
                ServerContainer {
                    name: "fpa-tunnel-demo".to_string(),
                    image: "cloudflare/cloudflared:2026.10.7".to_string(),
                    status: "Up 10 days".to_string(),
                    state: "running".to_string(),
                    health: "ok".to_string(),
                    ports: vec![],
                    is_tunnel: true,
                    cpu_pct: Some(0.5),
                    mem_mb: Some(36.0),
                },
            ],
            units: vec![
                ServerUnit {
                    name: "docker.service".to_string(),
                    active_state: "active".to_string(),
                    sub_state: "running".to_string(),
                    description: "Docker Engine".to_string(),
                    failed: false,
                },
                ServerUnit {
                    name: "tailscaled.service".to_string(),
                    active_state: "active".to_string(),
                    sub_state: "running".to_string(),
                    description: "Tailscale Node Agent".to_string(),
                    failed: false,
                },
            ],
            exposure: vec![ExposureItem {
                via: "Tailscale Serve".to_string(),
                public_url: "https://fpa-node-demo.tailnet.invalid".to_string(),
                target: "http://127.0.0.1:8080".to_string(),
                running: true,
                container: None,
            }],
            open_ports: vec!["127.0.0.1:8080 (nginx)".to_string()],
            history: history_points(22.0, 60.5, 82.5),
        },
        ServerDetail {
            summary: s3_summary,
            os_name: "Ubuntu 24.04.1 LTS (Synthetic)".to_string(),
            kernel: "6.8.0-demo-generic".to_string(),
            cpu_model: "Demo Virtual CPU x2".to_string(),
            containers: vec![],
            units: vec![
                ServerUnit {
                    name: "vault-backup.timer".to_string(),
                    active_state: "active".to_string(),
                    sub_state: "waiting".to_string(),
                    description: "Hourly Encrypted Backup Timer".to_string(),
                    failed: false,
                },
                ServerUnit {
                    name: "tailscaled.service".to_string(),
                    active_state: "active".to_string(),
                    sub_state: "running".to_string(),
                    description: "Tailscale Node Agent".to_string(),
                    failed: false,
                },
            ],
            exposure: vec![],
            open_ports: vec!["100.64.0.20:22 (sshd)".to_string()],
            history: history_points(8.0, 37.5, 58.4),
        },
    ]
}

fn synthetic_security_checks() -> Vec<SecurityCheck> {
    vec![
        SecurityCheck {
            id: "moa-app-demo:ssh_password_auth".to_string(),
            server_id: "moa-app-demo".to_string(),
            category: "ssh".to_string(),
            severity: "ok".to_string(),
            title: "SSH 비밀번호 로그인 비활성화".to_string(),
            detail: "PasswordAuthentication no · PermitRootLogin no 적용됨".to_string(),
            guide: "키 기반 인증만 허용된 상태입니다.".to_string(),
            ..Default::default()
        },
        SecurityCheck {
            id: "moa-app-demo:loopback_only".to_string(),
            server_id: "moa-app-demo".to_string(),
            category: "network".to_string(),
            severity: "ok".to_string(),
            title: "MOA·PostgreSQL·ERP 루프백 바인딩".to_string(),
            detail: "127.0.0.1:8080 / 5432 / 8781 만 열려 있음".to_string(),
            guide: "외부 포트가 직접 열리지 않아 터널 경로로만 접근됩니다.".to_string(),
            ..Default::default()
        },
        SecurityCheck {
            id: "fpa-node-demo:updates_security".to_string(),
            server_id: "fpa-node-demo".to_string(),
            category: "patch".to_string(),
            severity: "warn".to_string(),
            title: "FPA 수집 노드 보안 업데이트 2건 대기".to_string(),
            detail: "unattended-upgrades 적용 전 대기 패키지 2건 감지".to_string(),
            guide: "점검 시간에 보안 업데이트 설치를 실행하거나 확인 완료 처리하세요.".to_string(),
            ..Default::default()
        },
        SecurityCheck {
            id: "fpa-node-demo:disk_threshold".to_string(),
            server_id: "fpa-node-demo".to_string(),
            category: "storage".to_string(),
            severity: "warn".to_string(),
            title: "FPA 수집 노드 디스크 사용률 82.5%".to_string(),
            detail: "/ 파티션 사용률이 경고 임계치(80%)를 초과했습니다.".to_string(),
            guide: "도커 미사용 이미지 정리 및 오래된 임시 캐시를 확인하세요.".to_string(),
            ..Default::default()
        },
        SecurityCheck {
            id: "backup-vault-demo:backup_encryption".to_string(),
            server_id: "backup-vault-demo".to_string(),
            category: "backup".to_string(),
            severity: "ok".to_string(),
            title: "암호화 백업(restic) 정상 동작".to_string(),
            detail: "최근 매시간 백업 스냅샷 검증 통과".to_string(),
            guide: "복호화 키는 저장소 밖 오프라인 사본으로 보관하세요.".to_string(),
            ..Default::default()
        },
    ]
}

fn ensure_synthetic_seeded(mem: &mut OpsMemoryState) {
    if mem.seeded {
        return;
    }
    mem.seeded = true;
    let now_str = kst_now_rfc3339();
    mem.watchdog_targets = vec![
        WatchdogTargetStatus {
            id: "moa-server-local".to_string(),
            name: "MOA 웹 서버 (데모)".to_string(),
            kind: "http+systemd".to_string(),
            status: "ok".to_string(),
            uptime_sec: 1_245_600,
            consecutive_fails: 0,
            last_check_at: now_str.clone(),
            last_recovery_at: None,
            detail: "http://127.0.0.1:8080/tbox/api/health 200 OK · db=ok".to_string(),
        },
        WatchdogTargetStatus {
            id: "rea-erp-local".to_string(),
            name: "ERP 백엔드 (데모)".to_string(),
            kind: "http+systemd".to_string(),
            status: "ok".to_string(),
            uptime_sec: 840_200,
            consecutive_fails: 0,
            last_check_at: now_str.clone(),
            last_recovery_at: None,
            detail: "http://127.0.0.1:8781/__rea/health 200 OK".to_string(),
        },
        WatchdogTargetStatus {
            id: "fpa-node-demo".to_string(),
            name: "FPA 수집 노드 (데모)".to_string(),
            kind: "ssh-health".to_string(),
            status: "ok".to_string(),
            uptime_sec: 864_200,
            consecutive_fails: 0,
            last_check_at: now_str,
            last_recovery_at: Some(format_offset_min_ago(180)),
            detail: "tailscaled=Running · collector=healthy".to_string(),
        },
    ];

    let ev1_id = Uuid::new_v4();
    let ev2_id = Uuid::new_v4();
    mem.watchdog_seen_ids.insert(ev1_id);
    mem.watchdog_seen_ids.insert(ev2_id);
    mem.watchdog_events = vec![
        WatchdogEvent {
            event_id: ev2_id,
            timestamp: format_offset_min_ago(180),
            event_type: "recovery".to_string(),
            severity: "ok".to_string(),
            source: "moa-watchdog-demo".to_string(),
            target: "fpa-node-demo".to_string(),
            title: "[데모] FPA 수집 노드 자동 복구 완료".to_string(),
            detail: "Tailscale 재연결 후 헬스체크 200 OK 복귀 확인".to_string(),
            recovery_action: Some("tailscale_restart".to_string()),
        },
        WatchdogEvent {
            event_id: ev1_id,
            timestamp: format_offset_min_ago(183),
            event_type: "degraded".to_string(),
            severity: "warn".to_string(),
            source: "moa-watchdog-demo".to_string(),
            target: "fpa-node-demo".to_string(),
            title: "[데모] FPA 수집 노드 응답 지연 감지".to_string(),
            detail: "연속 2회 health 확인 실패로 복구 절차 시작".to_string(),
            recovery_action: Some("tailscale_restart".to_string()),
        },
    ];
}

fn load_security_acks_file(ops_dir: Option<&Path>, store: &OpsStore) -> HashMap<String, SecurityAckRecord> {
    if let Some(dir) = ops_dir {
        if let Ok(Some(bytes)) = safe_read_capped(dir, "security-acks.json") {
            if let Ok(map) = serde_json::from_slice::<HashMap<String, SecurityAckRecord>>(&bytes) {
                return map;
            }
        }
        return HashMap::new();
    }
    let mut mem = store.inner.lock().expect("ops store lock");
    ensure_synthetic_seeded(&mut mem);
    mem.security_acks.clone()
}

fn load_watchdog_events_from_dir(dir: &Path) -> Vec<WatchdogEvent> {
    let Ok(Some(bytes)) = safe_read_capped(dir, "watchdog-events.jsonl") else {
        return Vec::new();
    };
    let text = String::from_utf8_lossy(&bytes);
    let mut events = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Ok(ev) = serde_json::from_str::<WatchdogEvent>(trimmed) {
            events.push(ev);
        }
    }
    events.reverse();
    events.truncate(MAX_WATCHDOG_EVENTS);
    events
}

fn load_watchdog_read_map(dir: &Path) -> HashMap<i64, String> {
    let Ok(Some(bytes)) = safe_read_capped(dir, "watchdog-read.json") else {
        return HashMap::new();
    };
    let Ok(raw) = serde_json::from_slice::<HashMap<String, String>>(&bytes) else {
        return HashMap::new();
    };
    let mut out = HashMap::new();
    for (k, v) in raw {
        if let Ok(uid) = k.parse::<i64>() {
            out.insert(uid, v);
        }
    }
    out
}

fn count_unread_events(events: &[WatchdogEvent], last_read: Option<&str>) -> usize {
    let cutoff = last_read.and_then(|s| DateTime::parse_from_rfc3339(s).ok());
    events
        .iter()
        .filter(|ev| matches!(ev.event_type.as_str(), "incident" | "degraded" | "recovery"))
        .filter(|ev| match (cutoff, DateTime::parse_from_rfc3339(&ev.timestamp).ok()) {
            (Some(c), Some(ts)) => ts > c,
            (None, _) => true,
            (Some(_), None) => false,
        })
        .count()
}

fn load_watchdog_state(
    ops_dir: Option<&Path>,
    store: &OpsStore,
    user_id: i64,
    data_mode: &str,
) -> WatchdogReport {
    if let Some(dir) = ops_dir {
        let wf = safe_read_capped(dir, "watchdog.json")
            .ok()
            .flatten()
            .and_then(|b| serde_json::from_slice::<WatchdogFile>(&b).ok())
            .unwrap_or_default();
        let events = load_watchdog_events_from_dir(dir);
        let reads = load_watchdog_read_map(dir);
        let unread_count = count_unread_events(&events, reads.get(&user_id).map(String::as_str));
        let updated_at = if !wf.updated_at.is_empty() {
            wf.updated_at
        } else if let Some(first) = events.first() {
            first.timestamp.clone()
        } else {
            kst_now_rfc3339()
        };
        return WatchdogReport {
            data_mode: data_mode.to_string(),
            updated_at,
            unread_count,
            targets: wf.targets,
            events,
        };
    }

    let mut mem = store.inner.lock().expect("ops store lock");
    ensure_synthetic_seeded(&mut mem);
    let last_read = mem.watchdog_read_by_user.get(&user_id).map(String::as_str);
    let unread_count = count_unread_events(&mem.watchdog_events, last_read);
    WatchdogReport {
        data_mode: data_mode.to_string(),
        updated_at: mem
            .watchdog_events
            .first()
            .map(|e| e.timestamp.clone())
            .unwrap_or_else(kst_now_rfc3339),
        unread_count,
        targets: mem.watchdog_targets.clone(),
        events: mem.watchdog_events.clone(),
    }
}

pub fn unread_watchdog_count(ops_dir: Option<&Path>, store: &OpsStore, user_id: i64) -> usize {
    if let Some(dir) = ops_dir {
        let events = load_watchdog_events_from_dir(dir);
        let reads = load_watchdog_read_map(dir);
        return count_unread_events(&events, reads.get(&user_id).map(String::as_str));
    }
    let mut mem = store.inner.lock().expect("ops store lock");
    ensure_synthetic_seeded(&mut mem);
    let last_read = mem.watchdog_read_by_user.get(&user_id).map(String::as_str);
    count_unread_events(&mem.watchdog_events, last_read)
}

pub fn mark_watchdog_read(
    ops_dir: Option<&Path>,
    store: &OpsStore,
    user_id: i64,
) -> Result<String, OpsActionError> {
    let now_str = kst_now_rfc3339();
    if let Some(dir) = ops_dir {
        let mut map = load_watchdog_read_map(dir);
        map.insert(user_id, now_str.clone());
        let raw_map: HashMap<String, String> =
            map.into_iter().map(|(k, v)| (k.to_string(), v)).collect();
        let bytes = serde_json::to_vec_pretty(&raw_map)
            .map_err(|_| OpsActionError::Storage("읽음 상태를 저장하지 못했습니다"))?;
        safe_write_atomic(dir, "watchdog-read.json", &bytes)
            .map_err(|_| OpsActionError::Storage("읽음 상태 파일을 쓰지 못했습니다"))?;
        return Ok(now_str);
    }

    let mut mem = store.inner.lock().expect("ops store lock");
    ensure_synthetic_seeded(&mut mem);
    mem.watchdog_read_by_user.insert(user_id, now_str.clone());
    Ok(now_str)
}

fn load_servers_snapshot(ops_dir: Option<&Path>) -> (String, String, Vec<ServerDetail>) {
    if let Some(dir) = ops_dir {
        if let Ok(Some(bytes)) = safe_read_capped(dir, "snapshot.json") {
            if let Ok(parsed) = serde_json::from_slice::<SnapshotFile>(&bytes) {
                let ts = if parsed.generated_at.is_empty() {
                    kst_now_rfc3339()
                } else {
                    parsed.generated_at
                };
                return ("live".to_string(), ts, parsed.servers);
            }
        }
    }
    (
        "synthetic".to_string(),
        kst_now_rfc3339(),
        synthetic_servers(),
    )
}

fn summarize_security(checks: &[SecurityCheck]) -> SecuritySummary {
    let mut sum = SecuritySummary {
        total: checks.len(),
        ..Default::default()
    };
    for c in checks {
        if c.acked {
            sum.acked += 1;
        }
        match c.severity.as_str() {
            "crit" => sum.crit += 1,
            "warn" => sum.warn += 1,
            "info" => sum.info += 1,
            _ => sum.ok += 1,
        }
    }
    sum
}

pub fn load_security_report(ops_dir: Option<&Path>, store: &OpsStore) -> SecurityReport {
    let (data_mode, _, _) = load_servers_snapshot(ops_dir);
    let acks = load_security_acks_file(ops_dir, store);

    let (collected_at, mut checks) = if data_mode == "live" {
        if let Some(dir) = ops_dir {
            if let Ok(Some(bytes)) = safe_read_capped(dir, "security.json") {
                if let Ok(parsed) = serde_json::from_slice::<SecurityFile>(&bytes) {
                    let ts = if parsed.collected_at.is_empty() {
                        kst_now_rfc3339()
                    } else {
                        parsed.collected_at
                    };
                    (ts, parsed.checks)
                } else {
                    (kst_now_rfc3339(), Vec::new())
                }
            } else {
                (kst_now_rfc3339(), Vec::new())
            }
        } else {
            (kst_now_rfc3339(), Vec::new())
        }
    } else {
        (kst_now_rfc3339(), synthetic_security_checks())
    };

    for check in &mut checks {
        if let Some(ack) = acks.get(&check.id) {
            check.acked = ack.acked;
            check.ack_note = ack.note.clone();
            check.ack_by = ack.actor.clone();
            check.ack_at = Some(ack.updated_at.clone());
        }
    }
    let summary = summarize_security(&checks);
    SecurityReport {
        data_mode,
        collected_at,
        summary,
        checks,
    }
}

pub fn set_security_ack(
    ops_dir: Option<&Path>,
    store: &OpsStore,
    check_id: &str,
    acked: bool,
    note: Option<&str>,
    actor: &str,
) -> Result<SecurityReport, OpsActionError> {
    if !is_valid_check_id(check_id) {
        return Err(OpsActionError::BadRequest("점검 항목 ID 형식이 올바르지 않습니다"));
    }
    let clean_note = note
        .map(|n| sanitize_text(n, 300))
        .filter(|n| !n.is_empty());
    let now_str = kst_now_rfc3339();

    let report = load_security_report(ops_dir, store);
    if !report.checks.iter().any(|c| c.id == check_id) {
        return Err(OpsActionError::NotFound("보안 점검 항목을 찾을 수 없습니다"));
    }

    let rec = SecurityAckRecord {
        acked,
        note: clean_note,
        actor: Some(sanitize_text(actor, 64)),
        updated_at: now_str,
    };

    if let Some(dir) = ops_dir {
        let mut acks = load_security_acks_file(Some(dir), store);
        acks.insert(check_id.to_string(), rec);
        let bytes = serde_json::to_vec_pretty(&acks)
            .map_err(|_| OpsActionError::Storage("보안 확인 상태를 직렬화하지 못했습니다"))?;
        safe_write_atomic(dir, "security-acks.json", &bytes)
            .map_err(|_| OpsActionError::Storage("보안 확인 상태를 저장하지 못했습니다"))?;
    } else {
        let mut mem = store.inner.lock().expect("ops store lock");
        ensure_synthetic_seeded(&mut mem);
        mem.security_acks.insert(check_id.to_string(), rec);
    }

    Ok(load_security_report(ops_dir, store))
}

fn load_jobs_from_dir(dir: &Path) -> Vec<OpsJob> {
    let jobs_dir = dir.join("jobs");
    let Ok(meta) = fs::symlink_metadata(&jobs_dir) else {
        return Vec::new();
    };
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Vec::new();
    }
    let Ok(rd) = fs::read_dir(&jobs_dir) else {
        return Vec::new();
    };
    let mut jobs = Vec::new();
    for entry in rd.flatten() {
        let fname = entry.file_name();
        let Some(name_str) = fname.to_str() else {
            continue;
        };
        if !name_str.ends_with(".json") || name_str.starts_with('.') {
            continue;
        }
        let stem = name_str.trim_end_matches(".json");
        if Uuid::parse_str(stem).is_err() {
            continue;
        }
        let rel = format!("jobs/{name_str}");
        if let Ok(Some(bytes)) = safe_read_capped(dir, &rel) {
            if let Ok(job) = serde_json::from_slice::<OpsJob>(&bytes) {
                jobs.push(job);
            }
        }
    }
    jobs.sort_by(|a, b| b.created_at.cmp(&a.created_at));
    jobs.truncate(MAX_MEMORY_JOBS);
    jobs
}

pub fn list_jobs(ops_dir: Option<&Path>, store: &OpsStore) -> Vec<OpsJob> {
    if let Some(dir) = ops_dir {
        if matches!(safe_read_capped(dir, "snapshot.json"), Ok(Some(_))) {
            return load_jobs_from_dir(dir);
        }
    }
    let mem = store.inner.lock().expect("ops store lock");
    mem.jobs.clone()
}

pub fn get_job(ops_dir: Option<&Path>, store: &OpsStore, job_id: Uuid) -> Option<OpsJob> {
    if let Some(dir) = ops_dir {
        if matches!(safe_read_capped(dir, "snapshot.json"), Ok(Some(_))) {
            let rel = format!("jobs/{job_id}.json");
            if let Ok(Some(bytes)) = safe_read_capped(dir, &rel) {
                if let Ok(job) = serde_json::from_slice::<OpsJob>(&bytes) {
                    return Some(job);
                }
            }
            return None;
        }
    }
    let mem = store.inner.lock().expect("ops store lock");
    mem.jobs.iter().find(|j| j.job_id == job_id).cloned()
}

pub fn create_action_job(
    ops_dir: Option<&Path>,
    store: &OpsStore,
    req: ActionRequest,
) -> Result<OpsJob, OpsActionError> {
    let Some(spec) = find_action(&req.action_id) else {
        return Err(OpsActionError::BadRequest("허용되지 않은 작업입니다"));
    };
    if !is_valid_server_id(&req.server_id) {
        return Err(OpsActionError::BadRequest("서버 ID 형식이 올바르지 않습니다"));
    }

    let (data_mode, _, servers) = load_servers_snapshot(ops_dir);
    let Some(server) = servers.iter().find(|s| s.summary.id == req.server_id) else {
        return Err(OpsActionError::NotFound("대상 서버를 찾을 수 없습니다"));
    };

    let clean_target = match spec.target_kind {
        None => {
            if req.target.as_deref().is_some_and(|t| !t.trim().is_empty()) {
                return Err(OpsActionError::BadRequest("이 작업에는 대상 이름을 지정할 수 없습니다"));
            }
            None
        }
        Some(kind) => {
            let raw = req.target.as_deref().map(str::trim).unwrap_or("");
            if !is_valid_target_name(raw) {
                return Err(OpsActionError::BadRequest("대상 이름 형식이 올바르지 않습니다"));
            }
            let exists = match kind {
                "unit" => server.units.iter().any(|u| u.name == raw),
                "container" => server.containers.iter().any(|c| {
                    c.name == raw && (spec.id != "entry_close" && spec.id != "entry_open" || c.is_tunnel)
                }),
                _ => false,
            };
            if !exists {
                return Err(OpsActionError::NotFound("서버에서 지정한 대상을 찾을 수 없습니다"));
            }
            Some(raw.to_string())
        }
    };

    let job_id = Uuid::new_v4();
    let now_str = kst_now_rfc3339();
    let reason = sanitize_text(&req.reason_text, 500);
    if reason.is_empty() {
        return Err(OpsActionError::BadRequest("작업 사유를 입력해 주세요"));
    }

    if data_mode == "live" {
        let dir = ops_dir.ok_or(OpsActionError::Storage("작업 폴더 설정이 없습니다"))?;
        let job = OpsJob {
            job_id,
            action_id: spec.id.to_string(),
            label: spec.label.to_string(),
            server_id: req.server_id,
            target: clean_target,
            reason_text: reason,
            actor: sanitize_text(&req.actor, 64),
            status: "queued".to_string(),
            exit_code: None,
            output: "[대기] 수집기 워커가 작업을 수거하기를 기다리는 중입니다.".to_string(),
            created_at: now_str,
            finished_at: None,
        };
        let bytes = serde_json::to_vec_pretty(&job)
            .map_err(|_| OpsActionError::Storage("작업 요청 직렬화에 실패했습니다"))?;
        let rel = format!("jobs/{job_id}.json");
        safe_write_atomic(dir, &rel, &bytes)
            .map_err(|_| OpsActionError::Storage("작업 스풀 파일을 저장하지 못했습니다"))?;
        return Ok(job);
    }

    let target_desc = clean_target
        .as_deref()
        .map(|t| format!(" ({t})"))
        .unwrap_or_default();
    let job = OpsJob {
        job_id,
        action_id: spec.id.to_string(),
        label: spec.label.to_string(),
        server_id: req.server_id.clone(),
        target: clean_target,
        reason_text: reason,
        actor: sanitize_text(&req.actor, 64),
        status: "simulated".to_string(),
        exit_code: Some(0),
        output: format!(
            "[합성 데모] {} · {}{} 실행 요청을 모의 처리했습니다.\n실운영 서버에서는 OPS_DATA_DIR/jobs/{}.json 을 통해 워커가 허용 목록 명령만 실행합니다.",
            req.server_id, spec.label, target_desc, job_id
        ),
        created_at: now_str.clone(),
        finished_at: Some(now_str),
    };
    let mut mem = store.inner.lock().expect("ops store lock");
    mem.jobs.insert(0, job.clone());
    mem.jobs.truncate(MAX_MEMORY_JOBS);
    Ok(job)
}

pub fn load_overview(ops_dir: Option<&Path>, store: &OpsStore, user_id: i64) -> OpsOverview {
    let (data_mode, generated_at, mut servers) = load_servers_snapshot(ops_dir);
    let mut alerts = Vec::new();
    for srv in &mut servers {
        let srv_alerts = evaluate_server_alerts(&srv.summary, &srv.units);
        let crit = srv_alerts.iter().filter(|a| a.level == "crit").count();
        let warn = srv_alerts.iter().filter(|a| a.level == "warn").count();
        srv.summary.alerts_crit = crit;
        srv.summary.alerts_warn = warn;
        if !srv.summary.online {
            srv.summary.status = "offline".to_string();
        } else if crit > 0 {
            srv.summary.status = "crit".to_string();
        } else if warn > 0 {
            srv.summary.status = "warn".to_string();
        } else if srv.summary.status.is_empty() {
            srv.summary.status = "ok".to_string();
        }
        alerts.extend(srv_alerts);
    }
    alerts.sort_by(|a, b| {
        let rank = |l: &str| match l {
            "crit" => 0,
            "warn" => 1,
            _ => 2,
        };
        rank(&a.level).cmp(&rank(&b.level))
    });

    let sec = load_security_report(ops_dir, store);
    let watchdog = load_watchdog_state(ops_dir, store, user_id, &data_mode);
    let recent_jobs = list_jobs(ops_dir, store);

    let summary = OverviewSummary {
        servers_total: servers.len(),
        servers_online: servers.iter().filter(|s| s.summary.online).count(),
        alerts_crit: alerts.iter().filter(|a| a.level == "crit").count(),
        alerts_warn: alerts.iter().filter(|a| a.level == "warn").count(),
        containers_running: servers
            .iter()
            .map(|s| {
                s.containers
                    .iter()
                    .filter(|c| c.state == "running")
                    .count()
            })
            .sum(),
        containers_total: servers.iter().map(|s| s.containers.len()).sum(),
        security_open: sec
            .checks
            .iter()
            .filter(|c| !c.acked && matches!(c.severity.as_str(), "crit" | "warn"))
            .count(),
        watchdog_down: watchdog
            .targets
            .iter()
            .filter(|t| matches!(t.status.as_str(), "down" | "degraded" | "crit"))
            .count(),
    };
    let unread_watchdog = watchdog.unread_count;

    OpsOverview {
        data_mode,
        generated_at,
        summary,
        alerts,
        servers,
        actions: OPS_ACTIONS,
        security_summary: sec.summary,
        watchdog,
        unread_watchdog,
        recent_jobs,
    }
}

pub fn load_server_detail(
    ops_dir: Option<&Path>,
    store: &OpsStore,
    server_id: &str,
) -> Option<ServerDetail> {
    if !is_valid_server_id(server_id) {
        return None;
    }
    let ov = load_overview(ops_dir, store, 0);
    ov.servers
        .into_iter()
        .find(|s| s.summary.id == server_id)
}

pub fn load_watchdog_report(ops_dir: Option<&Path>, store: &OpsStore, user_id: i64) -> WatchdogReport {
    let (data_mode, _, _) = load_servers_snapshot(ops_dir);
    load_watchdog_state(ops_dir, store, user_id, &data_mode)
}

pub fn ingest_watchdog_event(
    ops_dir: Option<&Path>,
    audit_log_file: &Path,
    store: &OpsStore,
    input: WatchdogEventInput,
) -> Result<WatchdogIngestResult, OpsIngestError> {
    if !matches!(
        input.event_type.as_str(),
        "incident" | "degraded" | "recovery" | "heartbeat"
    ) {
        return Err(OpsIngestError::BadRequest("지원하지 않는 event_type 입니다"));
    }
    if !matches!(input.severity.as_str(), "crit" | "warn" | "ok" | "info") {
        return Err(OpsIngestError::BadRequest("지원하지 않는 severity 입니다"));
    }

    let source = sanitize_text(&input.source, 64);
    let target = sanitize_text(&input.target, 64);
    let title = sanitize_text(&input.title, 200);
    let detail = sanitize_text(&input.detail, 1000);
    if source.is_empty() || target.is_empty() || title.is_empty() {
        return Err(OpsIngestError::BadRequest("source, target, title 은 필수입니다"));
    }

    let recovery_action = input
        .recovery_action
        .as_deref()
        .map(|s| sanitize_text(s, 64))
        .filter(|s| !s.is_empty());

    let timestamp = input
        .timestamp
        .as_deref()
        .filter(|s| DateTime::parse_from_rfc3339(s).is_ok())
        .map(str::to_string)
        .unwrap_or_else(kst_now_rfc3339);

    let ev = WatchdogEvent {
        event_id: input.event_id,
        timestamp: timestamp.clone(),
        event_type: input.event_type,
        severity: input.severity,
        source,
        target,
        title,
        detail,
        recovery_action,
    };

    let data_mode = if ops_dir.is_some() {
        "live".to_string()
    } else {
        "synthetic".to_string()
    };

    if let Some(dir) = ops_dir {
        let existing = load_watchdog_events_from_dir(dir);
        if let Some(dup) = existing.iter().find(|e| e.event_id == ev.event_id) {
            return Ok(WatchdogIngestResult {
                event_id: dup.event_id,
                deduplicated: true,
                data_mode,
                alerts_log_written: false,
                stored_event: dup.clone(),
            });
        }
        let line = serde_json::to_string(&ev)
            .map_err(|_| OpsIngestError::Storage("워치독 이벤트 직렬화 실패"))?;
        safe_append_line(dir, "watchdog-events.jsonl", &line)
            .map_err(|_| OpsIngestError::Storage("워치독 이벤트 로그를 쓰지 못했습니다"))?;

        let mut wf = safe_read_capped(dir, "watchdog.json")
            .ok()
            .flatten()
            .and_then(|b| serde_json::from_slice::<WatchdogFile>(&b).ok())
            .unwrap_or_default();
        wf.updated_at = timestamp.clone();
        let target_status = match ev.event_type.as_str() {
            "incident" => "down",
            "degraded" => "degraded",
            _ => "ok",
        };
        if let Some(t) = wf.targets.iter_mut().find(|t| t.id == ev.target || t.name == ev.target) {
            t.status = target_status.to_string();
            t.last_check_at = timestamp.clone();
            if ev.event_type == "recovery" {
                t.consecutive_fails = 0;
                t.last_recovery_at = Some(timestamp.clone());
            } else if ev.event_type == "incident" || ev.event_type == "degraded" {
                t.consecutive_fails = t.consecutive_fails.saturating_add(1);
            }
            if !ev.detail.is_empty() {
                t.detail = ev.detail.clone();
            }
        } else {
            wf.targets.push(WatchdogTargetStatus {
                id: ev.target.clone(),
                name: ev.target.clone(),
                kind: "watchdog".to_string(),
                status: target_status.to_string(),
                uptime_sec: 0,
                consecutive_fails: if matches!(ev.event_type.as_str(), "incident" | "degraded") {
                    1
                } else {
                    0
                },
                last_check_at: timestamp.clone(),
                last_recovery_at: if ev.event_type == "recovery" {
                    Some(timestamp.clone())
                } else {
                    None
                },
                detail: ev.detail.clone(),
            });
        }
        if let Ok(wf_bytes) = serde_json::to_vec_pretty(&wf) {
            let _ = safe_write_atomic(dir, "watchdog.json", &wf_bytes);
        }
    } else {
        let mut mem = store.inner.lock().expect("ops store lock");
        ensure_synthetic_seeded(&mut mem);
        if mem.watchdog_seen_ids.contains(&ev.event_id) {
            let dup = mem
                .watchdog_events
                .iter()
                .find(|e| e.event_id == ev.event_id)
                .cloned()
                .unwrap_or(ev);
            return Ok(WatchdogIngestResult {
                event_id: dup.event_id,
                deduplicated: true,
                data_mode,
                alerts_log_written: false,
                stored_event: dup,
            });
        }
        mem.watchdog_seen_ids.insert(ev.event_id);
        mem.watchdog_events.insert(0, ev.clone());
        mem.watchdog_events.truncate(MAX_WATCHDOG_EVENTS);
        if let Some(t) = mem.watchdog_targets.iter_mut().find(|t| t.id == ev.target) {
            t.status = match ev.event_type.as_str() {
                "incident" => "down".to_string(),
                "degraded" => "degraded".to_string(),
                _ => "ok".to_string(),
            };
            t.last_check_at = timestamp.clone();
            if ev.event_type == "recovery" {
                t.consecutive_fails = 0;
                t.last_recovery_at = Some(timestamp.clone());
            }
        }
    }

    let alerts_log_written = if matches!(ev.event_type.as_str(), "incident" | "degraded" | "recovery") {
        let rule = if ev.event_type == "recovery" {
            "AL-31"
        } else {
            "AL-30"
        };
        let subject = if ev.event_type == "recovery" {
            "recovered"
        } else {
            "incident"
        };
        let alert_rec = json!({
            "raised_at": ev.timestamp,
            "rule": rule,
            "origin": "system",
            "dispatch": "immediate",
            "title": ev.title,
            "evidence": {
                "subject": subject,
                "source": ev.source,
                "target": ev.target,
                "event_id": ev.event_id,
                "severity": ev.severity,
            }
        });
        append_alerts_log_line(audit_log_file, &alert_rec)
    } else {
        false
    };

    Ok(WatchdogIngestResult {
        event_id: ev.event_id,
        deduplicated: false,
        data_mode,
        alerts_log_written,
        stored_event: ev,
    })
}

pub fn format_watchdog_dm_body(ev: &WatchdogEvent) -> String {
    let tag = match ev.event_type.as_str() {
        "recovery" => "[워치독 복구]",
        "incident" => "[워치독 장애]",
        "degraded" => "[워치독 주의]",
        _ => "[워치독 알림]",
    };
    let mut msg = format!("{tag} {}\n대상: {} (출처: {})", ev.title, ev.target, ev.source);
    if !ev.detail.is_empty() {
        msg.push_str("\n내용: ");
        msg.push_str(&ev.detail);
    }
    if let Some(ref act) = ev.recovery_action {
        msg.push_str("\n조치: ");
        msg.push_str(act);
    }
    msg.chars().take(4000).collect()
}

pub fn has_path_traversal(raw: &str) -> bool {
    Path::new(raw)
        .components()
        .any(|c| matches!(c, Component::ParentDir))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(prefix: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("time")
            .as_nanos();
        let p = std::env::temp_dir().join(format!("moa_ops_test_{prefix}_{nanos}_{}", Uuid::new_v4()));
        fs::create_dir_all(&p).expect("mkdir");
        p
    }

    #[test]
    fn allowlist_and_validation_reject_unknown_and_traversal() {
        assert!(find_action("health_check").is_some());
        assert!(find_action("security_update").is_some_and(|a| a.requires_totp));
        assert!(find_action("service_restart").is_some_and(|a| a.target_kind == Some("unit")));
        assert!(find_action("custom_cmd").is_none());
        assert!(find_action("rm -rf /").is_none());

        assert!(is_valid_server_id("moa-app_01"));
        assert!(!is_valid_server_id("../etc"));
        assert!(!is_valid_server_id("BAD_UPPER"));

        assert!(is_valid_target_name("moa-rust.service"));
        assert!(is_valid_target_name("worker@1.service"));
        assert!(!is_valid_target_name("../passwd"));
        assert!(!is_valid_target_name("a;ls"));
        assert!(!is_valid_target_name("foo bar"));

        assert!(is_valid_check_id("moa-app:ssh_password_auth"));
        assert!(!is_valid_check_id("../bad"));
    }

    #[test]
    fn safe_read_rejects_traversal_symlinks_and_oversized_files() {
        let root = temp_dir("fs");
        safe_write_atomic(&root, "snapshot.json", br#"{"servers":[]}"#).expect("write ok");
        assert!(safe_read_capped(&root, "snapshot.json").expect("read").is_some());
        assert_eq!(safe_read_capped(&root, "../etc/passwd"), Err(OpsFsError::InvalidPath));
        assert_eq!(safe_read_capped(&root, "a\\b"), Err(OpsFsError::InvalidPath));

        let huge = vec![b'a'; (MAX_OPS_FILE_BYTES as usize) + 16];
        let huge_path = root.join("huge.json");
        fs::write(&huge_path, huge).expect("write huge");
        assert_eq!(safe_read_capped(&root, "huge.json"), Err(OpsFsError::TooLarge));

        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("/etc/hosts", root.join("link.json")).expect("symlink");
            assert_eq!(safe_read_capped(&root, "link.json"), Err(OpsFsError::SymlinkRejected));
        }

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn synthetic_overview_has_rfc5737_ips_and_populated_widgets() {
        let store = OpsStore::new();
        let ov = load_overview(None, &store, 1);
        assert_eq!(ov.data_mode, "synthetic");
        assert_eq!(ov.servers.len(), 3);
        assert!(ov.servers.iter().all(|s| s.summary.host.starts_with("192.0.2.")));
        assert!(ov.summary.servers_total == 3);
        assert!(!ov.alerts.is_empty());
        assert!(!ov.watchdog.targets.is_empty());
        assert!(!ov.watchdog.events.is_empty());
        assert_eq!(ov.actions.len(), OPS_ACTIONS.len());
    }

    #[test]
    fn evaluate_server_alerts_triggers_deterministic_thresholds() {
        let summary = ServerSummary {
            id: "s1".to_string(),
            name: "테스트".to_string(),
            online: true,
            cpu_pct: 96.0,
            mem_pct: 86.0,
            disk_pct: 91.0,
            swap_pct: 55.0,
            updates_security: 3,
            reboot_required: true,
            ssh_fail_24h: 25,
            failed_units: 1,
            tailscale_online: false,
            ..Default::default()
        };
        let units = vec![ServerUnit {
            name: "bad.service".to_string(),
            failed: true,
            ..Default::default()
        }];
        let alerts = evaluate_server_alerts(&summary, &units);
        let codes: HashSet<&str> = alerts.iter().map(|a| a.code.as_str()).collect();
        for expected in [
            "cpu_crit",
            "mem_warn",
            "disk_crit",
            "swap_warn",
            "failed_units",
            "updates_security",
            "reboot_required",
            "ssh_fail",
            "tailscale_offline",
        ] {
            assert!(codes.contains(expected), "missing alert {expected}");
        }

        let offline = ServerSummary {
            id: "s2".to_string(),
            name: "오프라인".to_string(),
            online: false,
            ..Default::default()
        };
        let off_alerts = evaluate_server_alerts(&offline, &[]);
        assert_eq!(off_alerts.len(), 1);
        assert_eq!(off_alerts[0].code, "offline");
        assert_eq!(off_alerts[0].level, "crit");
    }

    #[test]
    fn live_snapshot_and_job_spool_work_with_strict_target_checks() {
        let dir = temp_dir("live");
        let snap = json!({
            "generated_at": "2026-12-08T10:00:00+09:00",
            "servers": [{
                "summary": {
                    "id": "node-a",
                    "name": "노드 A",
                    "host": "192.0.2.50",
                    "online": true,
                    "tailscale_online": true
                },
                "units": [{"name": "moa-rust.service", "active_state": "active", "sub_state": "running", "failed": false}],
                "containers": [
                    {"name": "cf-tunnel", "state": "running", "is_tunnel": true},
                    {"name": "erp-app", "state": "running", "is_tunnel": false}
                ]
            }]
        });
        safe_write_atomic(&dir, "snapshot.json", &serde_json::to_vec(&snap).unwrap()).unwrap();

        let store = OpsStore::new();
        let ov = load_overview(Some(&dir), &store, 1);
        assert_eq!(ov.data_mode, "live");
        assert_eq!(ov.servers.len(), 1);

        // Reject unknown server, unknown unit, and non-tunnel container for entry_close
        assert_eq!(
            create_action_job(
                Some(&dir),
                &store,
                ActionRequest {
                    server_id: "missing".to_string(),
                    action_id: "health_check".to_string(),
                    target: None,
                    reason_text: "test".to_string(),
                    actor: "admin01".to_string(),
                }
            )
            .unwrap_err(),
            OpsActionError::NotFound("대상 서버를 찾을 수 없습니다")
        );
        assert_eq!(
            create_action_job(
                Some(&dir),
                &store,
                ActionRequest {
                    server_id: "node-a".to_string(),
                    action_id: "entry_close".to_string(),
                    target: Some("erp-app".to_string()),
                    reason_text: "not a tunnel".to_string(),
                    actor: "admin01".to_string(),
                }
            )
            .unwrap_err(),
            OpsActionError::NotFound("서버에서 지정한 대상을 찾을 수 없습니다")
        );

        let job = create_action_job(
            Some(&dir),
            &store,
            ActionRequest {
                server_id: "node-a".to_string(),
                action_id: "service_restart".to_string(),
                target: Some("moa-rust.service".to_string()),
                reason_text: "상태 점검 후 재시작".to_string(),
                actor: "admin01".to_string(),
            },
        )
        .expect("queued job");
        assert_eq!(job.status, "queued");
        assert_eq!(list_jobs(Some(&dir), &store).len(), 1);
        assert_eq!(get_job(Some(&dir), &store, job.job_id).unwrap().job_id, job.job_id);
        assert!(get_job(Some(&dir), &store, Uuid::new_v4()).is_none());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn security_ack_persists_in_live_and_synthetic_modes() {
        let store = OpsStore::new();
        let rep = set_security_ack(
            None,
            &store,
            "fpa-node-demo:updates_security",
            true,
            Some("점검 시간 적용 예정"),
            "admin01",
        )
        .expect("ack synthetic");
        assert_eq!(rep.summary.acked, 1);

        let dir = temp_dir("sec");
        safe_write_atomic(&dir, "snapshot.json", br#"{"servers":[]}"#).unwrap();
        let sec = json!({
            "collected_at": "2026-12-08T10:00:00+09:00",
            "checks": [{"id": "srv1:chk1", "server_id": "srv1", "severity": "warn", "title": "t"}]
        });
        safe_write_atomic(&dir, "security.json", &serde_json::to_vec(&sec).unwrap()).unwrap();
        let rep2 = set_security_ack(Some(&dir), &store, "srv1:chk1", true, Some("ok"), "admin01").unwrap();
        assert_eq!(rep2.summary.acked, 1);
        assert_eq!(rep2.checks[0].ack_by.as_deref(), Some("admin01"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn watchdog_ingest_deduplicates_writes_al30_al31_and_tracks_unread() {
        let dir = temp_dir("wd");
        let log_dir = dir.join("logs");
        fs::create_dir_all(&log_dir).unwrap();
        let audit_file = log_dir.join("audit.log");
        let store = OpsStore::new();

        let ev_id = Uuid::new_v4();
        let r1 = ingest_watchdog_event(
            Some(&dir),
            &audit_file,
            &store,
            WatchdogEventInput {
                event_id: ev_id,
                event_type: "incident".to_string(),
                severity: "crit".to_string(),
                source: "moa-watchdog".to_string(),
                target: "moa-server".to_string(),
                title: "MOA 서버 응답 없음".to_string(),
                detail: "3회 연속 503".to_string(),
                recovery_action: Some("restart-moa".to_string()),
                timestamp: Some("2026-12-08T10:00:00+09:00".to_string()),
            },
        )
        .expect("incident ingest");
        assert!(!r1.deduplicated);
        assert!(r1.alerts_log_written);

        // Duplicate event_id must deduplicate and not rewrite alerts.log
        let dup = ingest_watchdog_event(
            Some(&dir),
            &audit_file,
            &store,
            WatchdogEventInput {
                event_id: ev_id,
                event_type: "incident".to_string(),
                severity: "crit".to_string(),
                source: "moa-watchdog".to_string(),
                target: "moa-server".to_string(),
                title: "MOA 서버 응답 없음".to_string(),
                detail: "".to_string(),
                recovery_action: None,
                timestamp: None,
            },
        )
        .expect("dup ingest");
        assert!(dup.deduplicated);
        assert!(!dup.alerts_log_written);

        let rec_id = Uuid::new_v4();
        let r2 = ingest_watchdog_event(
            Some(&dir),
            &audit_file,
            &store,
            WatchdogEventInput {
                event_id: rec_id,
                event_type: "recovery".to_string(),
                severity: "ok".to_string(),
                source: "moa-watchdog".to_string(),
                target: "moa-server".to_string(),
                title: "MOA 서버 복구 완료".to_string(),
                detail: "200 OK".to_string(),
                recovery_action: Some("restart-moa".to_string()),
                timestamp: Some("2026-12-08T10:02:00+09:00".to_string()),
            },
        )
        .expect("recovery ingest");
        assert!(r2.alerts_log_written);

        let alerts_raw = fs::read_to_string(log_dir.join("alerts.log")).unwrap();
        let lines: Vec<&str> = alerts_raw.lines().collect();
        assert_eq!(lines.len(), 2);
        let l1: Value = serde_json::from_str(lines[0]).unwrap();
        let l2: Value = serde_json::from_str(lines[1]).unwrap();
        assert_eq!(l1["rule"], "AL-30");
        assert_eq!(l1["origin"], "system");
        assert_eq!(l2["rule"], "AL-31");
        assert_eq!(l2["evidence"]["subject"], "recovered");

        assert_eq!(unread_watchdog_count(Some(&dir), &store, 7), 2);
        mark_watchdog_read(Some(&dir), &store, 7).unwrap();
        assert_eq!(unread_watchdog_count(Some(&dir), &store, 7), 0);

        let _ = fs::remove_dir_all(&dir);
    }
}

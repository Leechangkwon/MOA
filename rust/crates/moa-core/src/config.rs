use std::collections::HashMap;
use std::fmt;
use std::fs;
use std::net::IpAddr;
use std::path::{Path, PathBuf};

use thiserror::Error;

/// Strict configuration loader mirroring `src/Env.php`:
/// - Only `KEY=VALUE` (`A-Z0-9_`), `#` comments, and blank lines are accepted.
/// - No variable interpolation or shell command execution.
/// - Missing required keys fail closed at startup rather than falling back to defaults.
#[derive(Clone)]
pub struct AppConfig {
    pub bind_addr: String,
    pub app_url: String,
    pub db_host: String,
    pub db_port: u16,
    pub db_name: String,
    pub db_user: String,
    pub db_pass: String,
    pub db_perm_user: Option<String>,
    pub db_perm_pass: Option<String>,
    pub app_secret: String,
    pub storage_dir: PathBuf,
    pub audit_log_file: PathBuf,
    pub repo_root: PathBuf,
    pub assets_dir: PathBuf,
    pub public_assets_dir: PathBuf,
    pub session_idle_min: i64,
    pub session_max_hours: i64,
    pub trusted_proxy_ips: Vec<IpAddr>,
    pub whiteboard_relay_secret: Option<String>,
    pub fetch_allowed_hosts: Option<String>,
    pub erp_upstream_url: Option<String>,
    pub erp_sso_secret: Option<String>,
    pub fpa_data_dir: Option<PathBuf>,
    pub ops_data_dir: Option<PathBuf>,
    pub ops_watchdog_token: Option<String>,
    pub ops_watchdog_sender_user: Option<String>,
}

impl fmt::Debug for AppConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AppConfig")
            .field("bind_addr", &self.bind_addr)
            .field("app_url", &self.app_url)
            .field("db_host", &self.db_host)
            .field("db_port", &self.db_port)
            .field("db_name", &self.db_name)
            .field("db_user", &self.db_user)
            .field("db_pass", &"[REDACTED]")
            .field("db_perm_user", &self.db_perm_user)
            .field(
                "db_perm_pass",
                &self.db_perm_pass.as_ref().map(|_| "[REDACTED]"),
            )
            .field("app_secret", &"[REDACTED]")
            .field("storage_dir", &self.storage_dir)
            .field("audit_log_file", &self.audit_log_file)
            .field("repo_root", &self.repo_root)
            .field("assets_dir", &self.assets_dir)
            .field("public_assets_dir", &self.public_assets_dir)
            .field("session_idle_min", &self.session_idle_min)
            .field("session_max_hours", &self.session_max_hours)
            .field("trusted_proxy_ips", &self.trusted_proxy_ips)
            .field(
                "whiteboard_relay_secret",
                &self.whiteboard_relay_secret.as_ref().map(|_| "[REDACTED]"),
            )
            .field("fetch_allowed_hosts", &self.fetch_allowed_hosts)
            .field("erp_upstream_url", &self.erp_upstream_url)
            .field(
                "erp_sso_secret",
                &self.erp_sso_secret.as_ref().map(|_| "[REDACTED]"),
            )
            .field("fpa_data_dir", &self.fpa_data_dir)
            .field("ops_data_dir", &self.ops_data_dir)
            .field(
                "ops_watchdog_token",
                &self.ops_watchdog_token.as_ref().map(|_| "[REDACTED]"),
            )
            .field("ops_watchdog_sender_user", &self.ops_watchdog_sender_user)
            .finish()
    }
}

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("설정 파일(.env)을 읽을 수 없습니다: {0}")]
    Io(#[from] std::io::Error),
    #[error("필수 설정 값이 없습니다: {0}")]
    MissingKey(&'static str),
    #[error("설정 값이 올바르지 않습니다: {0}")]
    InvalidValue(String),
}

impl AppConfig {
    pub fn load_from_file(path: impl AsRef<Path>) -> Result<Self, ConfigError> {
        let raw = fs::read_to_string(path)?;
        Self::parse_str(&raw)
    }

    pub fn parse_str(raw: &str) -> Result<Self, ConfigError> {
        let vars = parse_env_lines(raw);

        let bind_addr =
            get_optional(&vars, "BIND_ADDR").unwrap_or_else(|| "127.0.0.1:8080".to_string());
        let app_url = require_non_empty(&vars, "APP_URL")?;
        validate_app_url(&app_url)?;

        let db_host = require_non_empty(&vars, "DB_HOST")?;
        let db_port_raw = require_non_empty(&vars, "DB_PORT")?;
        let db_port: u16 = db_port_raw
            .parse()
            .map_err(|_| ConfigError::InvalidValue("DB_PORT는 1~65535 정수여야 합니다".to_string()))?;
        if db_port == 0 {
            return Err(ConfigError::InvalidValue(
                "DB_PORT는 1~65535 정수여야 합니다".to_string(),
            ));
        }
        let db_name = require_non_empty(&vars, "DB_NAME")?;
        let db_user = require_non_empty(&vars, "DB_USER")?;
        let db_pass = require_non_empty(&vars, "DB_PASS")?;
        let db_perm_user = get_optional(&vars, "DB_PERM_USER");
        let db_perm_pass = get_optional(&vars, "DB_PERM_PASS");
        if db_perm_user.is_some() ^ db_perm_pass.is_some() {
            return Err(ConfigError::InvalidValue(
                "DB_PERM_USER와 DB_PERM_PASS는 함께 설정해야 합니다".to_string(),
            ));
        }

        let app_secret = require_non_empty(&vars, "APP_SECRET")?;
        if app_secret.len() < 32 {
            return Err(ConfigError::InvalidValue(
                "APP_SECRET은 최소 32바이트 이상이어야 합니다".to_string(),
            ));
        }

        let storage_dir = PathBuf::from(require_non_empty(&vars, "STORAGE_DIR")?);
        let audit_log_file = PathBuf::from(require_non_empty(&vars, "AUDIT_LOG_FILE")?);
        let repo_root =
            PathBuf::from(get_optional(&vars, "REPO_ROOT").unwrap_or_else(|| "..".to_string()));
        let assets_dir =
            PathBuf::from(get_optional(&vars, "ASSETS_DIR").unwrap_or_else(|| "assets".to_string()));
        let public_assets_dir = PathBuf::from(
            get_optional(&vars, "PUBLIC_ASSETS_DIR").unwrap_or_else(|| "../public/assets".to_string()),
        );

        let session_idle_min = parse_positive_i64(
            get_optional(&vars, "SESSION_IDLE_MIN").as_deref(),
            crate::security::DEFAULT_SESSION_IDLE_MIN,
            "SESSION_IDLE_MIN",
        )?;
        let session_max_hours = parse_positive_i64(
            get_optional(&vars, "SESSION_MAX_HOURS").as_deref(),
            crate::security::DEFAULT_SESSION_MAX_HOURS,
            "SESSION_MAX_HOURS",
        )?;

        let trusted_raw =
            get_optional(&vars, "TRUSTED_PROXY_IPS").unwrap_or_else(|| "127.0.0.1,::1".to_string());
        let trusted_proxy_ips = parse_ip_list(&trusted_raw)?;

        let whiteboard_relay_secret = get_optional(&vars, "WHITEBOARD_RELAY_SECRET");
        let fetch_allowed_hosts = get_optional(&vars, "FETCH_ALLOWED_HOSTS");
        let erp_upstream_url = match get_optional(&vars, "ERP_UPSTREAM_URL") {
            Some(raw_url) => Some(validate_erp_upstream_url(&raw_url)?),
            None => None,
        };
        let erp_sso_secret = get_optional(&vars, "ERP_SSO_SECRET");
        if erp_upstream_url.is_some() {
            let Some(ref secret) = erp_sso_secret else {
                return Err(ConfigError::InvalidValue(
                    "ERP_UPSTREAM_URL 설정 시 ERP_SSO_SECRET(32바이트 이상)이 필요합니다"
                        .to_string(),
                ));
            };
            if secret.len() < 32 {
                return Err(ConfigError::InvalidValue(
                    "ERP_SSO_SECRET은 최소 32바이트 이상이어야 합니다".to_string(),
                ));
            }
        } else if let Some(ref secret) = erp_sso_secret {
            if secret.len() < 32 {
                return Err(ConfigError::InvalidValue(
                    "ERP_SSO_SECRET은 최소 32바이트 이상이어야 합니다".to_string(),
                ));
            }
        }

        let fpa_data_dir = get_optional(&vars, "FPA_DATA_DIR").map(PathBuf::from);
        if let Some(dir) = fpa_data_dir.as_ref() {
            if !dir.is_absolute() {
                return Err(ConfigError::InvalidValue(
                    "FPA_DATA_DIR은 절대 경로여야 합니다".to_string(),
                ));
            }
        }

        let ops_data_dir = get_optional(&vars, "OPS_DATA_DIR").map(PathBuf::from);
        if let Some(dir) = ops_data_dir.as_ref() {
            if !dir.is_absolute() {
                return Err(ConfigError::InvalidValue(
                    "OPS_DATA_DIR은 절대 경로여야 합니다".to_string(),
                ));
            }
        }

        let ops_watchdog_token = get_optional(&vars, "OPS_WATCHDOG_TOKEN");
        if let Some(ref tok) = ops_watchdog_token {
            if tok.len() < 32 {
                return Err(ConfigError::InvalidValue(
                    "OPS_WATCHDOG_TOKEN은 최소 32바이트 이상이어야 합니다".to_string(),
                ));
            }
        }

        let ops_watchdog_sender_user = get_optional(&vars, "OPS_WATCHDOG_SENDER_USER");
        if let Some(ref username) = ops_watchdog_sender_user {
            if !crate::security::validate_username(username) {
                return Err(ConfigError::InvalidValue(
                    "OPS_WATCHDOG_SENDER_USER는 유효한 사용자 아이디 형식이어야 합니다"
                        .to_string(),
                ));
            }
        }

        Ok(Self {
            bind_addr,
            app_url: app_url.trim_end_matches('/').to_string(),
            db_host,
            db_port,
            db_name,
            db_user,
            db_pass,
            db_perm_user,
            db_perm_pass,
            app_secret,
            storage_dir,
            audit_log_file,
            repo_root,
            assets_dir,
            public_assets_dir,
            session_idle_min,
            session_max_hours,
            trusted_proxy_ips,
            whiteboard_relay_secret,
            fetch_allowed_hosts,
            erp_upstream_url,
            erp_sso_secret,
            fpa_data_dir,
            ops_data_dir,
            ops_watchdog_token,
            ops_watchdog_sender_user,
        })
    }

    pub fn is_https(&self) -> bool {
        self.app_url.starts_with("https://")
    }
}

fn parse_positive_i64(raw: Option<&str>, default: i64, name: &str) -> Result<i64, ConfigError> {
    let Some(val) = raw else {
        return Ok(default);
    };
    let parsed: i64 = val
        .parse()
        .map_err(|_| ConfigError::InvalidValue(format!("{name}은 양의 정수여야 합니다")))?;
    if parsed <= 0 {
        return Err(ConfigError::InvalidValue(format!(
            "{name}은 1 이상이어야 합니다"
        )));
    }
    Ok(parsed)
}

fn parse_env_lines(raw: &str) -> HashMap<String, String> {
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
        if !is_valid_env_key(key) {
            continue;
        }
        let mut val = v.trim();
        if val.len() >= 2 {
            let bytes = val.as_bytes();
            let first = bytes[0];
            let last = bytes[bytes.len() - 1];
            if (first == b'"' && last == b'"') || (first == b'\'' && last == b'\'') {
                val = &val[1..val.len() - 1];
            }
        }
        vars.insert(key.to_string(), val.to_string());
    }
    vars
}

fn is_valid_env_key(key: &str) -> bool {
    let mut bytes = key.bytes();
    match bytes.next() {
        Some(b) if b.is_ascii_uppercase() => {}
        _ => return false,
    }
    bytes.all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
}

fn require_non_empty(vars: &HashMap<String, String>, key: &'static str) -> Result<String, ConfigError> {
    match vars.get(key) {
        Some(val) if !val.is_empty() => Ok(val.clone()),
        Some(_) => Err(ConfigError::InvalidValue(format!("{key} 값이 비어 있습니다"))),
        None => Err(ConfigError::MissingKey(key)),
    }
}

fn get_optional(vars: &HashMap<String, String>, key: &str) -> Option<String> {
    vars.get(key).filter(|v| !v.is_empty()).cloned()
}

fn validate_app_url(url: &str) -> Result<(), ConfigError> {
    let is_https = url.starts_with("https://");
    let is_local_http =
        url.starts_with("http://127.0.0.1") || url.starts_with("http://localhost");
    if !is_https && !is_local_http {
        return Err(ConfigError::InvalidValue(
            "APP_URL은 https:// 또는 로컬 개발용 http://127.0.0.1|localhost 여야 합니다".to_string(),
        ));
    }
    Ok(())
}

fn validate_erp_upstream_url(raw: &str) -> Result<String, ConfigError> {
    let trimmed = raw.trim().trim_end_matches('/');
    let rest = trimmed.strip_prefix("http://").ok_or_else(|| {
        ConfigError::InvalidValue(
            "ERP_UPSTREAM_URL은 루프백 http://127.0.0.1:<port> 또는 http://localhost:<port> 여야 합니다"
                .to_string(),
        )
    })?;
    if rest.is_empty()
        || rest.contains('/')
        || rest.contains('?')
        || rest.contains('#')
        || rest.contains('@')
    {
        return Err(ConfigError::InvalidValue(
            "ERP_UPSTREAM_URL에 경로·쿼리·인증정보를 포함할 수 없습니다".to_string(),
        ));
    }
    let (host, port_opt) = match rest.split_once(':') {
        Some((h, p)) => (h, Some(p)),
        None => (rest, None),
    };
    if host != "127.0.0.1" && host != "localhost" {
        return Err(ConfigError::InvalidValue(
            "ERP_UPSTREAM_URL은 루프백(127.0.0.1 또는 localhost)만 허용합니다".to_string(),
        ));
    }
    if let Some(p) = port_opt {
        let port: u16 = p.parse().map_err(|_| {
            ConfigError::InvalidValue("ERP_UPSTREAM_URL 포트는 1~65535 정수여야 합니다".to_string())
        })?;
        if port == 0 {
            return Err(ConfigError::InvalidValue(
                "ERP_UPSTREAM_URL 포트는 1~65535 정수여야 합니다".to_string(),
            ));
        }
    }
    Ok(trimmed.to_string())
}

fn parse_ip_list(raw: &str) -> Result<Vec<IpAddr>, ConfigError> {
    let mut ips = Vec::new();
    for part in raw.split(',') {
        let trimmed = part.trim();
        if trimmed.is_empty() {
            continue;
        }
        let ip: IpAddr = trimmed.parse().map_err(|_| {
            ConfigError::InvalidValue(format!(
                "TRUSTED_PROXY_IPS에 유효하지 않은 IP가 있습니다: {trimmed}"
            ))
        })?;
        ips.push(ip);
    }
    Ok(ips)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_env() -> &'static str {
        r#"
# sample comment
BIND_ADDR=127.0.0.1:8080
APP_URL="https://moa.qaredi.com/"
DB_HOST=127.0.0.1
DB_PORT=5432
DB_NAME=tbox_re
DB_USER=tbox_app
DB_PASS='super-secret-db-pass'
APP_SECRET=0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef
STORAGE_DIR=/var/lib/tbox-v2/storage
AUDIT_LOG_FILE=/var/log/tbox-v2/audit.log
ASSETS_DIR=/srv/moa/rust/assets
PUBLIC_ASSETS_DIR=/srv/moa/public/assets
SESSION_IDLE_MIN=30
SESSION_MAX_HOURS=8
TRUSTED_PROXY_IPS=127.0.0.1,::1
"#
    }

    #[test]
    fn parses_valid_env_and_redacts_secrets() {
        let cfg = AppConfig::parse_str(sample_env()).expect("valid env must parse");
        assert_eq!(cfg.app_url, "https://moa.qaredi.com");
        assert_eq!(cfg.db_port, 5432);
        assert_eq!(cfg.session_idle_min, 30);
        assert_eq!(cfg.session_max_hours, 8);
        assert_eq!(cfg.trusted_proxy_ips.len(), 2);

        let dbg = format!("{cfg:?}");
        assert!(!dbg.contains("super-secret-db-pass"));
        assert!(!dbg.contains("0123456789abcdef"));
        assert!(dbg.contains("[REDACTED]"));
    }

    #[test]
    fn uses_security_balanced_session_defaults_when_omitted() {
        let env: String = sample_env()
            .lines()
            .filter(|line| {
                !line.starts_with("SESSION_IDLE_MIN=") && !line.starts_with("SESSION_MAX_HOURS=")
            })
            .collect::<Vec<_>>()
            .join("\n");
        let cfg = AppConfig::parse_str(&env).expect("env without session keys must use defaults");
        assert_eq!(cfg.session_idle_min, 1440);
        assert_eq!(cfg.session_max_hours, 168);
    }

    #[test]
    fn fails_closed_on_missing_required_key() {
        let env = "APP_URL=https://moa.qaredi.com\nDB_HOST=127.0.0.1\n";
        let err = AppConfig::parse_str(env).expect_err("missing keys must fail");
        assert!(matches!(err, ConfigError::MissingKey(_)));
    }

    #[test]
    fn rejects_short_app_secret() {
        let env = sample_env().replace(
            "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
            "short",
        );
        let err = AppConfig::parse_str(&env).expect_err("short secret must fail");
        assert!(matches!(err, ConfigError::InvalidValue(_)));
    }

    #[test]
    fn validates_paired_perm_credentials() {
        let one_only = format!("{}\nDB_PERM_USER=tbox_perm\n", sample_env());
        assert!(matches!(
            AppConfig::parse_str(&one_only),
            Err(ConfigError::InvalidValue(_))
        ));

        let paired = format!(
            "{}\nDB_PERM_USER=tbox_perm\nDB_PERM_PASS=perm-secret-value\n",
            sample_env()
        );
        let cfg = AppConfig::parse_str(&paired).expect("paired perm credentials should parse");
        assert_eq!(cfg.db_perm_user.as_deref(), Some("tbox_perm"));
        let dbg = format!("{cfg:?}");
        assert!(!dbg.contains("perm-secret-value"));
    }

    #[test]
    fn parses_relay_secret_and_repo_root_options() {
        let with_opts = format!(
            "{}\nREPO_ROOT=/srv/moa\nWHITEBOARD_RELAY_SECRET=relay-super-secret-value-1234567890\n",
            sample_env()
        );
        let cfg = AppConfig::parse_str(&with_opts).expect("options should parse");
        assert_eq!(cfg.repo_root, PathBuf::from("/srv/moa"));
        let dbg = format!("{cfg:?}");
        assert!(!dbg.contains("relay-super-secret-value-1234567890"));
        assert!(dbg.contains("[REDACTED]"));
    }

    #[test]
    fn validates_erp_upstream_and_sso_secret() {
        let valid = format!(
            "{}\nERP_UPSTREAM_URL=http://127.0.0.1:8781/\nERP_SSO_SECRET=0123456789abcdef0123456789abcdef\n",
            sample_env()
        );
        let cfg = AppConfig::parse_str(&valid).expect("valid ERP config must parse");
        assert_eq!(cfg.erp_upstream_url.as_deref(), Some("http://127.0.0.1:8781"));
        let dbg = format!("{cfg:?}");
        assert!(!dbg.contains("0123456789abcdef0123456789abcdef"));

        let missing_secret = format!("{}\nERP_UPSTREAM_URL=http://127.0.0.1:8781\n", sample_env());
        assert!(matches!(
            AppConfig::parse_str(&missing_secret),
            Err(ConfigError::InvalidValue(_))
        ));

        let non_loopback = format!(
            "{}\nERP_UPSTREAM_URL=https://example.com\nERP_SSO_SECRET=0123456789abcdef0123456789abcdef\n",
            sample_env()
        );
        assert!(matches!(
            AppConfig::parse_str(&non_loopback),
            Err(ConfigError::InvalidValue(_))
        ));
    }

    #[test]
    fn parses_optional_fpa_data_dir() {
        let cfg = AppConfig::parse_str(&sample_env()).expect("sample env must parse");
        assert!(cfg.fpa_data_dir.is_none());

        let with_dir = format!("{}\nFPA_DATA_DIR=/var/lib/tbox-v2/fpa-data\n", sample_env());
        let cfg = AppConfig::parse_str(&with_dir).expect("absolute FPA_DATA_DIR must parse");
        assert_eq!(
            cfg.fpa_data_dir,
            Some(PathBuf::from("/var/lib/tbox-v2/fpa-data"))
        );

        let relative = format!("{}\nFPA_DATA_DIR=fpa-data\n", sample_env());
        assert!(matches!(
            AppConfig::parse_str(&relative),
            Err(ConfigError::InvalidValue(_))
        ));
    }

    #[test]
    fn parses_and_validates_ops_settings_and_redacts_token() {
        let cfg = AppConfig::parse_str(&sample_env()).expect("sample env must parse");
        assert!(cfg.ops_data_dir.is_none());
        assert!(cfg.ops_watchdog_token.is_none());
        assert!(cfg.ops_watchdog_sender_user.is_none());

        let valid = format!(
            "{}\nOPS_DATA_DIR=/var/lib/tbox-v2/ops-data\nOPS_WATCHDOG_TOKEN=watchdog-secret-token-value-123456\nOPS_WATCHDOG_SENDER_USER=moa.watchdog\n",
            sample_env()
        );
        let cfg = AppConfig::parse_str(&valid).expect("valid ops config must parse");
        assert_eq!(
            cfg.ops_data_dir,
            Some(PathBuf::from("/var/lib/tbox-v2/ops-data"))
        );
        assert_eq!(cfg.ops_watchdog_sender_user.as_deref(), Some("moa.watchdog"));
        let dbg = format!("{cfg:?}");
        assert!(!dbg.contains("watchdog-secret-token-value-123456"));
        assert!(dbg.contains("[REDACTED]"));

        let rel_dir = format!("{}\nOPS_DATA_DIR=ops-data\n", sample_env());
        assert!(matches!(
            AppConfig::parse_str(&rel_dir),
            Err(ConfigError::InvalidValue(_))
        ));

        let short_tok = format!("{}\nOPS_WATCHDOG_TOKEN=too-short\n", sample_env());
        assert!(matches!(
            AppConfig::parse_str(&short_tok),
            Err(ConfigError::InvalidValue(_))
        ));

        let bad_user = format!("{}\nOPS_WATCHDOG_SENDER_USER=Bad/User\n", sample_env());
        assert!(matches!(
            AppConfig::parse_str(&bad_user),
            Err(ConfigError::InvalidValue(_))
        ));
    }
}

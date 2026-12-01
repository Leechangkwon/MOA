use std::collections::HashSet;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::Path;
use std::time::Duration;

use reqwest::header::{HeaderMap, HeaderValue, COOKIE};
use reqwest::redirect::Policy;
use reqwest::Url;
use tokio::io::AsyncWriteExt;

pub const MAX_FETCH_BYTES: usize = 104_857_600;
pub const MAX_URL_BYTES: usize = 2048;
pub const MAX_REDIRECTS: usize = 3;
pub const CONNECT_TIMEOUT_SECS: u64 = 3;
pub const REQUEST_TIMEOUT_SECS: u64 = 10;
pub const COOKIE_MAX_PAIRS: usize = 20;
pub const COOKIE_MAX_BYTES: usize = 8192;
pub const FETCH_USER_AGENT: &str = "tbox-fetch/1";
pub const FALLBACK_FILENAME: &str = "download";

pub const PROVIDER_GOOGLE: &str = "google";
pub const PROVIDER_MICROSOFT: &str = "microsoft";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NormalizedLink {
    pub url: String,
    pub provider: Option<&'static str>,
    pub needs_login: bool,
    pub note: &'static str,
}

#[derive(Debug, Clone)]
pub struct FetchDenied {
    pub reason: &'static str,
    pub http_status: Option<u16>,
    pub host: Option<String>,
}

impl FetchDenied {
    pub fn new(reason: &'static str) -> Self {
        Self {
            reason,
            http_status: None,
            host: None,
        }
    }

    pub fn with_host(reason: &'static str, http_status: Option<u16>, host: impl Into<String>) -> Self {
        Self {
            reason,
            http_status,
            host: Some(host.into()),
        }
    }
}

#[derive(Debug, Clone)]
pub struct CheckedTarget {
    pub host: String,
    pub ip: IpAddr,
    pub url: String,
}

#[derive(Debug, Clone)]
pub struct DownloadedFetch {
    pub filename: String,
    pub hops: Vec<String>,
    pub host: String,
    pub ip: String,
    pub cookie_hops: usize,
    pub size_bytes: u64,
}

pub fn mask_short_url(url: &str) -> String {
    let mut masked = url.to_string();
    if let Some(at) = masked.rfind('@') {
        let sep_pos = ["//", "\\\\"]
            .iter()
            .filter_map(|sep| masked.find(sep).filter(|&p| p < at).map(|p| p + 2))
            .min()
            .unwrap_or(0);
        masked = format!("{}***{}", &masked[..sep_pos], &masked[at..]);
    }
    if masked.len() > 512 {
        let mut end = 512;
        while end > 0 && !masked.is_char_boundary(end) {
            end -= 1;
        }
        masked.truncate(end);
    }
    masked
}

fn is_valid_google_id(id: &str) -> bool {
    (10..=200).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

fn query_value(query: &str, key: &str) -> Option<String> {
    if query.is_empty() {
        return None;
    }
    for pair in query.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (name, val) = match pair.split_once('=') {
            Some((n, v)) => (n, Some(v)),
            None => (pair, None),
        };
        if percent_decode(name) == key {
            return Some(val.map(percent_decode).unwrap_or_default());
        }
    }
    None
}

fn percent_decode(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(h), Some(l)) = (
                (bytes[i + 1] as char).to_digit(16),
                (bytes[i + 2] as char).to_digit(16),
            ) {
                out.push(((h << 4) | l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn with_download_flag(url: &str) -> String {
    let hash_pos = url.find('#');
    let without_hash = hash_pos.map_or(url, |p| &url[..p]);
    let query = without_hash.split_once('?').map_or("", |(_, q)| q);
    if query_value(query, "download").is_some() {
        return url.to_string();
    }
    if query.is_empty() {
        format!("{without_hash}?download=1")
    } else {
        format!("{without_hash}&download=1")
    }
}

fn is_sharepoint_host(host: &str) -> bool {
    let Some(sub) = host.strip_suffix(".sharepoint.com") else {
        return false;
    };
    let core = sub
        .strip_suffix("-my")
        .or_else(|| sub.strip_suffix("-admin"))
        .unwrap_or(sub);
    !core.is_empty()
        && core.len() <= 63
        && !core.contains('.')
        && core.as_bytes()[0].is_ascii_alphanumeric()
        && core
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

/// Pure function mirroring `CloudLink::normalize`.
pub fn normalize_cloud_link(raw_url: &str) -> NormalizedLink {
    let plain = NormalizedLink {
        url: raw_url.to_string(),
        provider: None,
        needs_login: false,
        note: "",
    };
    if raw_url.is_empty()
        || raw_url.len() > MAX_URL_BYTES
        || raw_url.bytes().any(|b| b <= 0x20 || b == 0x7f)
    {
        return plain;
    }
    let Ok(parsed) = Url::parse(raw_url) else {
        return plain;
    };
    if parsed.scheme() != "https" {
        return plain;
    }
    let host = parsed
        .host_str()
        .unwrap_or("")
        .trim_end_matches('.')
        .to_ascii_lowercase();
    let path = parsed.path();
    let query = parsed.query().unwrap_or("");

    if is_sharepoint_host(&host) {
        return NormalizedLink {
            url: with_download_flag(raw_url),
            provider: Some(PROVIDER_MICROSOFT),
            needs_login: false,
            note: "sharepoint",
        };
    }
    if host == "onedrive.live.com" {
        return NormalizedLink {
            url: with_download_flag(raw_url),
            provider: Some(PROVIDER_MICROSOFT),
            needs_login: false,
            note: "onedrive",
        };
    }
    if host == "1drv.ms" {
        return NormalizedLink {
            url: raw_url.to_string(),
            provider: Some(PROVIDER_MICROSOFT),
            needs_login: false,
            note: "1drv",
        };
    }
    if host == "drive.google.com" {
        if let Some(rest) = path.strip_prefix("/file/d/") {
            let id = rest.split('/').next().unwrap_or("");
            if is_valid_google_id(id) {
                return NormalizedLink {
                    url: format!("https://drive.google.com/uc?export=download&id={id}"),
                    provider: Some(PROVIDER_GOOGLE),
                    needs_login: false,
                    note: "drive_file",
                };
            }
        }
        if path == "/open" {
            if let Some(id) = query_value(query, "id") {
                if is_valid_google_id(&id) {
                    return NormalizedLink {
                        url: format!("https://drive.google.com/uc?export=download&id={id}"),
                        provider: Some(PROVIDER_GOOGLE),
                        needs_login: false,
                        note: "drive_open",
                    };
                }
            }
        }
        return plain;
    }
    if host == "docs.google.com" {
        let mut segs = path.trim_start_matches('/').split('/');
        if let (Some(kind), Some("d"), Some(id)) = (segs.next(), segs.next(), segs.next()) {
            let fmt = match kind {
                "document" => Some("docx"),
                "spreadsheets" => Some("xlsx"),
                "presentation" => Some("pptx"),
                _ => None,
            };
            if let (Some(ext), true) = (fmt, is_valid_google_id(id)) {
                let note = match kind {
                    "document" => "docs_document",
                    "spreadsheets" => "docs_spreadsheets",
                    _ => "docs_presentation",
                };
                return NormalizedLink {
                    url: format!("https://docs.google.com/{kind}/d/{id}/export?format={ext}"),
                    provider: Some(PROVIDER_GOOGLE),
                    needs_login: false,
                    note,
                };
            }
        }
    }
    plain
}

pub fn cloud_follow_up(url: &str, provider: Option<&str>) -> String {
    if provider != Some(PROVIDER_MICROSOFT) {
        return url.to_string();
    }
    let Ok(parsed) = Url::parse(url) else {
        return url.to_string();
    };
    let host = parsed
        .host_str()
        .unwrap_or("")
        .trim_end_matches('.')
        .to_ascii_lowercase();
    if host == "onedrive.live.com" {
        with_download_flag(url)
    } else {
        url.to_string()
    }
}

pub fn is_valid_fetch_host_format(host: &str) -> bool {
    if host.is_empty() || host.len() > 253 || !host.contains('.') {
        return false;
    }
    let labels: Vec<&str> = host.split('.').collect();
    if labels.len() < 2 {
        return false;
    }
    for label in labels {
        if label.is_empty() || label.len() > 63 {
            return false;
        }
        let b = label.as_bytes();
        if !b[0].is_ascii_alphanumeric() || !b[b.len() - 1].is_ascii_alphanumeric() {
            return false;
        }
        if !b
            .iter()
            .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || *ch == b'-')
        {
            return false;
        }
    }
    true
}

pub fn is_ip_or_numeric_host(host: &str) -> bool {
    if host == "localhost"
        || host.contains('[')
        || host.parse::<IpAddr>().is_ok()
        || host.starts_with("0x")
    {
        return true;
    }
    let no_dots = host.replace('.', "");
    !no_dots.is_empty() && no_dots.bytes().all(|b| b.is_ascii_digit())
}

pub fn parse_target(raw_url: &str) -> Result<(String, String), FetchDenied> {
    if raw_url.len() > MAX_URL_BYTES || raw_url.bytes().any(|b| b <= 0x20 || b == 0x7f) {
        return Err(FetchDenied::new("bad_request"));
    }
    let Some((raw_scheme, rest)) = raw_url.split_once("://") else {
        if let Some((sch, _)) = raw_url.split_once(':') {
            if !sch.is_empty()
                && sch
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'.' | b'-'))
            {
                return Err(FetchDenied::new("scheme"));
            }
        }
        return Err(FetchDenied::new("host_not_allowed"));
    };
    if !raw_scheme.eq_ignore_ascii_case("https") {
        return Err(FetchDenied::new("scheme"));
    }

    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    if authority.contains('@') {
        return Err(FetchDenied::new("host_not_allowed"));
    }

    // Extract port if present before bracket/IPv6 check
    if !authority.starts_with('[') {
        if let Some((_, raw_port)) = authority.rsplit_once(':') {
            if raw_port.is_empty() || raw_port.parse::<u16>().ok() != Some(443) {
                return Err(FetchDenied::new("port"));
            }
        }
    }

    let Ok(parsed) = Url::parse(raw_url) else {
        return Err(FetchDenied::new("host_not_allowed"));
    };
    if let Some(p) = parsed.port() {
        if p != 443 {
            return Err(FetchDenied::new("port"));
        }
    }
    let host = parsed
        .host_str()
        .unwrap_or("")
        .trim_end_matches('.')
        .to_ascii_lowercase();
    if host.is_empty()
        || host.len() > 253
        || !host
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'-'))
    {
        return Err(FetchDenied::new("host_not_allowed"));
    }
    if is_ip_or_numeric_host(&host) {
        return Err(FetchDenied::with_host("host_not_allowed", None, host));
    }

    let path = if parsed.path().is_empty() {
        "/"
    } else {
        parsed.path()
    };
    let rebuilt = match parsed.query() {
        Some(q) => format!("https://{host}{path}?{q}"),
        None => format!("https://{host}{path}"),
    };
    Ok((host, rebuilt))
}

pub fn provider_host_allowed(provider: Option<&str>, host: &str) -> bool {
    let Some(p) = provider else {
        return false;
    };
    if host.is_empty() {
        return false;
    }
    let suffixes: &[&str] = match p {
        PROVIDER_GOOGLE => &[".googleusercontent.com", "drive.usercontent.google.com"],
        PROVIDER_MICROSOFT => &[".files.1drv.com", ".sharepoint.com"],
        _ => return false,
    };
    for &pat in suffixes {
        if pat.starts_with('.') {
            if host.len() > pat.len() && host.ends_with(pat) {
                return true;
            }
        } else if host == pat {
            return true;
        }
    }
    false
}

pub fn is_private_v4(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    o[0] == 0                                          // 0.0.0.0/8
        || o[0] == 10                                  // 10.0.0.0/8
        || (o[0] == 100 && (o[1] & 0xc0) == 64)       // 100.64.0.0/10 CGNAT
        || o[0] == 127                                 // 127.0.0.0/8 loopback
        || (o[0] == 169 && o[1] == 254)               // 169.254.0.0/16 link-local / cloud metadata
        || (o[0] == 172 && (o[1] & 0xf0) == 16)       // 172.16.0.0/12
        || (o[0] == 192 && o[1] == 0 && o[2] == 0)    // 192.0.0.0/24
        || (o[0] == 192 && o[1] == 0 && o[2] == 2)    // 192.0.2.0/24 TEST-NET-1
        || (o[0] == 192 && o[1] == 168)               // 192.168.0.0/16
        || (o[0] == 198 && (o[1] & 0xfe) == 18)       // 198.18.0.0/15
        || (o[0] == 198 && o[1] == 51 && o[2] == 100) // 198.51.100.0/24 TEST-NET-2
        || (o[0] == 203 && o[1] == 0 && o[2] == 113)  // 203.0.113.0/24 TEST-NET-3
        || o[0] >= 224                                 // multicast 224/4 + reserved 240/4
}

pub fn is_private_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_private_v4(v4),
        IpAddr::V6(v6) => {
            if let Some(mapped) = v6.to_ipv4_mapped() {
                if is_private_v4(mapped) {
                    return true;
                }
            }
            if let Some(compat) = v6.to_ipv4() {
                // Catches ::ffff:a.b.c.d and ::a.b.c.d
                let seg = v6.segments();
                if (seg[..6] == [0, 0, 0, 0, 0, 0] || seg[..6] == [0, 0, 0, 0, 0, 0xffff])
                    && is_private_v4(compat)
                {
                    return true;
                }
            }
            let seg = v6.segments();
            v6.is_loopback()
                || v6.is_unspecified()
                || (seg[0] & 0xfe00) == 0xfc00 // fc00::/7 ULA
                || (seg[0] & 0xffc0) == 0xfe80 // fe80::/10 link-local
                || (seg[0] & 0xff00) == 0xff00 // ff00::/8 multicast
                || (seg[0] == 0xffff && seg[1] == 0) // ::ffff:0:0/96 prefix check
                || (seg[0] == 0x2001 && seg[1] == 0x0db8) // 2001:db8::/32 doc
                || (seg[0] == 0x0064 && seg[1] == 0xff9b) // 64:ff9b::/96 NAT64
        }
    }
}

pub fn parse_env_allowed_hosts(raw_env: &str) -> Result<Vec<String>, &'static str> {
    let mut out = Vec::new();
    for item in raw_env.split(',') {
        let host = item.trim().to_ascii_lowercase();
        if host.is_empty() {
            continue;
        }
        if host.contains('*') || host.chars().any(char::is_whitespace) {
            return Err("FETCH_ALLOWED_HOSTS contains wildcard or whitespace");
        }
        if is_valid_fetch_host_format(&host) && !out.contains(&host) {
            out.push(host);
        }
    }
    Ok(out)
}

pub async fn resolve_public_ip(host: &str) -> Result<IpAddr, FetchDenied> {
    let Ok(addrs) = tokio::net::lookup_host((host, 443)).await else {
        return Err(FetchDenied::with_host("private_ip", None, host));
    };
    let mut ips: Vec<IpAddr> = Vec::new();
    let mut seen = HashSet::new();
    for addr in addrs {
        if seen.insert(addr.ip()) {
            ips.push(addr.ip());
        }
    }
    if ips.is_empty() {
        return Err(FetchDenied::with_host("private_ip", None, host));
    }
    for &ip in &ips {
        if is_private_ip(ip) {
            return Err(FetchDenied::with_host("private_ip", None, host));
        }
    }
    Ok(ips[0])
}

pub async fn check_fetch_target(
    raw_url: &str,
    allowed_hosts: &[String],
    download_provider: Option<&str>,
) -> Result<CheckedTarget, FetchDenied> {
    let (host, rebuilt) = parse_target(raw_url)?;
    if !allowed_hosts.iter().any(|h| h == &host) && !provider_host_allowed(download_provider, &host)
    {
        return Err(FetchDenied::with_host("host_not_allowed", None, host));
    }
    let ip = resolve_public_ip(&host).await?;
    Ok(CheckedTarget {
        host,
        ip,
        url: rebuilt,
    })
}

pub fn redirect_step(
    location: &str,
    hop: usize,
    allowed_hosts: &[String],
    provider: Option<&str>,
) -> Result<(String, String), FetchDenied> {
    if hop > MAX_REDIRECTS || location.is_empty() || location.len() > MAX_URL_BYTES {
        return Err(FetchDenied::new("redirect"));
    }
    let (host, rebuilt) = match parse_target(location) {
        Ok(v) => v,
        Err(e) => {
            if e.reason == "bad_request" {
                return Err(FetchDenied::new("redirect"));
            }
            return Err(e);
        }
    };
    if !allowed_hosts.iter().any(|h| h == &host) && !provider_host_allowed(provider, &host) {
        return Err(FetchDenied::with_host("host_not_allowed", None, host));
    }
    Ok((host, rebuilt))
}

pub fn absolute_location(location: &str, base: &str) -> String {
    let loc = location.trim();
    if loc.is_empty() {
        return String::new();
    }
    if loc.starts_with("//") {
        return format!("https:{loc}");
    }
    if let Some((sch, _)) = loc.split_once(':') {
        if !sch.is_empty()
            && sch
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'.' | b'-'))
        {
            return loc.to_string();
        }
    }
    let Ok(base_url) = Url::parse(base) else {
        return String::new();
    };
    base_url.join(loc).map(|u| u.to_string()).unwrap_or_default()
}

pub fn cookie_header_for_hop(set_cookies: &[String], prev_host: &str, next_host: &str) -> String {
    let prev = prev_host.trim().trim_end_matches('.').to_ascii_lowercase();
    let next = next_host.trim().trim_end_matches('.').to_ascii_lowercase();
    if prev.is_empty() || prev != next {
        return String::new();
    }
    let mut pairs = Vec::new();
    for line in set_cookies {
        if pairs.len() >= COOKIE_MAX_PAIRS {
            break;
        }
        let semi = line.find(';').unwrap_or(line.len());
        let pair = line[..semi].trim();
        let Some((k, v)) = pair.split_once('=') else {
            continue;
        };
        let name = k.trim();
        let val = v.trim();
        if name.is_empty()
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+.^_`|~-".contains(&b))
            || val
                .bytes()
                .any(|b| b <= 0x20 || b == 0x7f || b == b';' || b == b',')
        {
            continue;
        }
        pairs.push(format!("{name}={val}"));
    }
    let joined = pairs.join("; ");
    if joined.len() > COOKIE_MAX_BYTES {
        String::new()
    } else {
        joined
    }
}

pub fn is_html_content_type(ct: &str) -> bool {
    let main = ct
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    matches!(main.as_str(), "text/html" | "application/xhtml+xml")
}

fn clean_extracted_name(raw: &str) -> Option<String> {
    let base = raw.replace('\\', "/");
    let seg = base.rsplit('/').next().unwrap_or("");
    let clean: String = seg.chars().filter(|&c| !c.is_control()).collect();
    let trimmed = clean.trim();
    if trimmed.is_empty() || trimmed == "." || trimmed == ".." {
        return None;
    }
    let mut s = trimmed.to_string();
    if s.len() > 255 {
        let mut end = 255;
        while end > 0 && !s.is_char_boundary(end) {
            end -= 1;
        }
        s.truncate(end);
    }
    if s.is_empty() {
        None
    } else {
        Some(s)
    }
}

pub fn filename_from_response(disposition: &str, url: &str) -> String {
    if !disposition.is_empty() {
        let lower = disposition.to_ascii_lowercase();
        if let Some(pos) = lower.find("filename*") {
            if let Some(after_eq) = disposition[pos + 9..].split_once('=').map(|x| x.1.trim()) {
                let first = after_eq.split(';').next().unwrap_or("").trim();
                let parts: Vec<&str> = first.splitn(3, '\'').collect();
                if parts.len() == 3 && parts[0].trim().eq_ignore_ascii_case("utf-8") {
                    if let Some(n) = clean_extracted_name(&percent_decode(parts[2].trim())) {
                        return n;
                    }
                }
            }
        }
        if let Some(pos) = lower.find("filename") {
            if let Some(after_eq) = disposition[pos + 8..].split_once('=').map(|x| x.1.trim()) {
                let raw_val = if let Some(stripped) = after_eq.strip_prefix('"') {
                    stripped.split('"').next().unwrap_or("")
                } else {
                    after_eq.split(';').next().unwrap_or("").trim()
                };
                if let Some(n) = clean_extracted_name(raw_val) {
                    return n;
                }
            }
        }
    }
    if let Ok(parsed) = Url::parse(url) {
        if let Some(seg) = parsed.path_segments().and_then(|s| s.last()) {
            if let Some(n) = clean_extracted_name(&percent_decode(seg)) {
                return n;
            }
        }
    }
    FALLBACK_FILENAME.to_string()
}

pub async fn ssrf_safe_download(
    initial: CheckedTarget,
    tmp_path: &Path,
    allowed_hosts: &[String],
    provider: Option<&str>,
) -> Result<DownloadedFetch, FetchDenied> {
    let mut url = initial.url;
    let mut host = initial.host;
    let mut ip = initial.ip;
    let mut hops = vec![host.clone()];
    let mut cookie = String::new();
    let mut cookie_hops = 0usize;

    for step in 0..=MAX_REDIRECTS {
        if !cookie.is_empty() {
            cookie_hops += 1;
        }
        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(Policy::none())
            .https_only(true)
            .connect_timeout(Duration::from_secs(CONNECT_TIMEOUT_SECS))
            .timeout(Duration::from_secs(REQUEST_TIMEOUT_SECS))
            .resolve(&host, SocketAddr::new(ip, 443))
            .build()
            .map_err(|_| FetchDenied::with_host("fetch_failed", None, host.clone()))?;

        let mut req = client.get(&url).header("User-Agent", FETCH_USER_AGENT);
        if !cookie.is_empty() {
            if let Ok(hv) = HeaderValue::from_str(&cookie) {
                req = req.header(COOKIE, hv);
            }
        }

        let mut resp = req
            .send()
            .await
            .map_err(|_| FetchDenied::with_host("fetch_failed", None, host.clone()))?;
        let status = resp.status().as_u16();
        let headers: &HeaderMap = resp.headers();
        let location = headers
            .get("location")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .trim()
            .to_string();
        let disposition = headers
            .get("content-disposition")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string();
        let content_type = headers
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string();
        let set_cookies: Vec<String> = headers
            .get_all("set-cookie")
            .iter()
            .take(64)
            .filter_map(|v| v.to_str().ok().map(|s| s.trim().to_string()))
            .collect();

        if (300..400).contains(&status) {
            if location.is_empty() {
                return Err(FetchDenied::with_host("redirect", Some(status), host));
            }
            let abs = absolute_location(&location, &url);
            let next = cloud_follow_up(&abs, provider);
            let (_, next_rebuilt) = redirect_step(&next, step + 1, allowed_hosts, provider)
                .map_err(|mut e| {
                    e.http_status = Some(status);
                    if e.host.is_none() {
                        e.host = Some(host.clone());
                    }
                    e
                })?;
            let checked = check_fetch_target(&next_rebuilt, allowed_hosts, provider).await?;
            let prev_host = host;
            url = checked.url;
            host = checked.host;
            ip = checked.ip;
            hops.push(host.clone());
            cookie = cookie_header_for_hop(&set_cookies, &prev_host, &host);
            continue;
        }

        if status != 200 {
            return Err(FetchDenied::with_host("fetch_failed", Some(status), host));
        }

        if provider.is_some() && is_html_content_type(&content_type) {
            return Err(FetchDenied::with_host("needs_login", Some(status), host));
        }

        if let Some(len) = resp.content_length() {
            if len > MAX_FETCH_BYTES as u64 {
                return Err(FetchDenied::with_host("too_large", Some(status), host));
            }
        }

        let mut file = tokio::fs::File::create(tmp_path)
            .await
            .map_err(|_| FetchDenied::with_host("fetch_failed", Some(status), host.clone()))?;
        let mut received: u64 = 0;
        while let Some(chunk) = resp
            .chunk()
            .await
            .map_err(|_| FetchDenied::with_host("fetch_failed", Some(status), host.clone()))?
        {
            received += chunk.len() as u64;
            if received > MAX_FETCH_BYTES as u64 {
                return Err(FetchDenied::with_host("too_large", Some(status), host));
            }
            file.write_all(&chunk)
                .await
                .map_err(|_| FetchDenied::with_host("fetch_failed", Some(status), host.clone()))?;
        }
        file.flush()
            .await
            .map_err(|_| FetchDenied::with_host("fetch_failed", Some(status), host.clone()))?;

        return Ok(DownloadedFetch {
            filename: filename_from_response(&disposition, &url),
            hops,
            host,
            ip: ip.to_string(),
            cookie_hops,
            size_bytes: received,
        });
    }

    Err(FetchDenied::with_host("redirect", None, host))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_and_metadata_ips_blocked() {
        assert!(is_private_ip("127.0.0.1".parse().unwrap()));
        assert!(is_private_ip("10.0.1.5".parse().unwrap()));
        assert!(is_private_ip("172.16.0.1".parse().unwrap()));
        assert!(is_private_ip("192.168.1.1".parse().unwrap()));
        assert!(is_private_ip("169.254.169.254".parse().unwrap()));
        assert!(is_private_ip("100.64.0.1".parse().unwrap()));
        assert!(is_private_ip("::1".parse().unwrap()));
        assert!(is_private_ip("fe80::1".parse().unwrap()));
        assert!(is_private_ip("fc00::1".parse().unwrap()));
        assert!(is_private_ip("::ffff:127.0.0.1".parse().unwrap()));
        assert!(is_private_ip("::ffff:169.254.169.254".parse().unwrap()));
        assert!(!is_private_ip("8.8.8.8".parse().unwrap()));
        assert!(!is_private_ip("1.1.1.1".parse().unwrap()));
    }

    #[test]
    fn cloud_link_and_target_validation() {
        let g = normalize_cloud_link("https://drive.google.com/file/d/1AbCdEfGhIjKlMnOpQrStUvWxYz/view");
        assert_eq!(g.provider, Some("google"));
        assert_eq!(g.url, "https://drive.google.com/uc?export=download&id=1AbCdEfGhIjKlMnOpQrStUvWxYz");

        assert!(parse_target("http://example.com/a").is_err());
        assert!(parse_target("https://user:pass@example.com/a").is_err());
        assert!(parse_target("https://example.com:8443/a").is_err());
        assert!(parse_target("https://127.0.0.1/a").is_err());
        assert!(parse_target("https://2130706433/a").is_err());
        assert_eq!(
            parse_target("https://Drive.Google.Com./file?a=1#frag").unwrap(),
            (
                "drive.google.com".to_string(),
                "https://drive.google.com/file?a=1".to_string()
            )
        );
    }

    #[test]
    fn redirect_and_cookie_isolation() {
        let allowed = vec!["drive.google.com".to_string()];
        assert!(redirect_step(
            "https://doc-08-sheets.googleusercontent.com/dl",
            1,
            &allowed,
            Some(PROVIDER_GOOGLE)
        )
        .is_ok());
        assert!(redirect_step(
            "https://evil.googleusercontent.com.attacker.tld/dl",
            1,
            &allowed,
            Some(PROVIDER_GOOGLE)
        )
        .is_err());
        assert!(redirect_step("https://drive.google.com/x", 4, &allowed, None).is_err());

        let sc = vec!["FedAuth=secret; Path=/; HttpOnly".to_string()];
        assert_eq!(
            cookie_header_for_hop(&sc, "a.sharepoint.com", "a.sharepoint.com"),
            "FedAuth=secret"
        );
        assert_eq!(
            cookie_header_for_hop(&sc, "a.sharepoint.com", "b.sharepoint.com"),
            ""
        );
    }
}

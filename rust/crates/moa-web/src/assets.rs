use std::collections::HashMap;
use std::path::Path;
use std::time::UNIX_EPOCH;

use serde::Deserialize;
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, Deserialize)]
pub struct AppConfigEntry {
    pub key: String,
    pub name: String,
    #[serde(default)]
    pub desc: String,
    #[serde(default)]
    pub icon: String,
    pub path: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub group: String,
    #[serde(default)]
    pub order: i32,
    /// 비어 있으면 모두에게 보인다. "Manager"면 관리자·팀장, "Admin"이면 관리자만 앱 목록에 나온다.
    #[serde(default)]
    pub min_role: String,
}

impl AppConfigEntry {
    pub fn visible_to_role(&self, role: &str) -> bool {
        match self.min_role.as_str() {
            "" => true,
            "Admin" => role == "Admin",
            "Manager" => matches!(role, "Admin" | "Manager"),
            _ => false,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct ChangelogEntry {
    pub version: String,
    #[serde(default)]
    pub level: String,
    #[serde(default)]
    pub released_at: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub changes: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct LegalDocsMeta {
    pub versions: HashMap<String, String>,
}

pub fn asset_url(assets_dir: &Path, rel: &str) -> String {
    let clean = rel.trim_start_matches('/');
    let full = assets_dir.join(clean);
    match std::fs::metadata(&full).and_then(|m| m.modified()) {
        Ok(mt) => match mt.duration_since(UNIX_EPOCH) {
            Ok(d) => format!("/tbox/assets/{clean}?v={}", d.as_secs()),
            Err(_) => format!("/tbox/assets/{clean}"),
        },
        Err(_) => format!("/tbox/assets/{clean}"),
    }
}

pub fn asset_hash_12(assets_dir: &Path, rel: &str) -> String {
    let clean = rel.trim_start_matches('/');
    let full = assets_dir.join(clean);
    let Ok(bytes) = std::fs::read(&full) else {
        return String::new();
    };
    let digest = Sha256::digest(&bytes);
    hex::encode(digest)[..12].to_string()
}

pub fn load_apps(repo_root: &Path) -> Vec<AppConfigEntry> {
    let path = repo_root.join("config").join("apps.json");
    let Ok(raw) = std::fs::read_to_string(&path) else {
        return Vec::new();
    };
    let Ok(mut list) = serde_json::from_str::<Vec<AppConfigEntry>>(&raw) else {
        return Vec::new();
    };
    list.sort_by_key(|a| a.order);
    list
}

pub fn load_legal_docs_config(repo_root: &Path) -> LegalDocsMeta {
    let path = repo_root.join("config").join("legal.json");
    let mut versions = HashMap::new();
    if let Ok(raw) = std::fs::read_to_string(&path) {
        if let Ok(map) = serde_json::from_str::<serde_json::Value>(&raw) {
            for doc in ["privacy", "terms"] {
                if let Some(last_ver) = map
                    .get(doc)
                    .and_then(|v| v.as_array())
                    .and_then(|arr| arr.last())
                    .and_then(|item| item.get("version"))
                    .and_then(|v| v.as_str())
                {
                    versions.insert(doc.to_string(), last_ver.to_string());
                }
            }
            if let Some(ai_ver) = map
                .get("ai_overseas")
                .and_then(|v| v.get("version"))
                .and_then(|v| v.as_str())
            {
                versions.insert("ai_overseas".to_string(), ai_ver.to_string());
            }
        }
    }
    versions
        .entry("terms".to_string())
        .or_insert_with(|| "2026-10-08".to_string());
    versions
        .entry("privacy".to_string())
        .or_insert_with(|| "2026-11-06".to_string());
    versions
        .entry("ai_overseas".to_string())
        .or_insert_with(|| "2026-10-08".to_string());
    LegalDocsMeta { versions }
}

pub fn load_version_changelog(repo_root: &Path) -> (String, Vec<ChangelogEntry>) {
    let version = std::fs::read_to_string(repo_root.join("VERSION"))
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|_| "0.0.0".to_string());
    let changelog = std::fs::read_to_string(repo_root.join("CHANGELOG.json"))
        .ok()
        .and_then(|raw| serde_json::from_str::<Vec<ChangelogEntry>>(&raw).ok())
        .unwrap_or_default();
    (version, changelog)
}

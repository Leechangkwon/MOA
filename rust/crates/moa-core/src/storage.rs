use std::path::{Path, PathBuf};

use uuid::Uuid;

use crate::AppError;

/// Generates a UUIDv4-based storage filename (`<uuid>.<ext>`), keeping original filenames out of disk paths.
pub fn new_stored_name(ext: &str) -> Result<String, AppError> {
    if ext.is_empty()
        || ext.len() > 10
        || !ext
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
    {
        return Err(AppError::BadRequest("허용되지 않는 확장자 형태입니다".to_string()));
    }
    Ok(format!("{}.{ext}", Uuid::new_v4()))
}

/// Validates `<36-char-uuid>.<1..10 lowercase ascii alnum>`.
pub fn is_valid_stored_name(name: &str) -> bool {
    let Some((uuid_part, ext_part)) = name.split_once('.') else {
        return false;
    };
    if ext_part.is_empty()
        || ext_part.len() > 10
        || !ext_part
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
    {
        return false;
    }
    Uuid::parse_str(uuid_part).is_ok()
}

/// Builds the 2-level sharded path `<base>/<uuid[0..2]>/<uuid[2..4]>/<stored_name>` inside `base_dir`.
pub fn storage_path_for(base_dir: &Path, stored_name: &str) -> Result<PathBuf, AppError> {
    if !is_valid_stored_name(stored_name) {
        return Err(AppError::BadRequest("허용되지 않는 저장 이름입니다".to_string()));
    }
    let canonical_base = std::fs::canonicalize(base_dir)
        .map_err(|e| AppError::Internal(format!("storage base error: {e}")))?;

    let prefix1 = &stored_name[0..2];
    let prefix2 = &stored_name[2..4];
    let dir = canonical_base.join(prefix1).join(prefix2);
    if dir.exists() {
        let canonical_dir = std::fs::canonicalize(&dir)
            .map_err(|e| AppError::Internal(format!("storage dir error: {e}")))?;
        if !canonical_dir.starts_with(&canonical_base) {
            return Err(AppError::Forbidden);
        }
        return Ok(canonical_dir.join(stored_name));
    }
    Ok(dir.join(stored_name))
}

/// Returns sibling `tmp` directory (`<storage_dir>/../tmp`), matching `src/Storage.php`.
pub fn tmp_dir_for(base_dir: &Path) -> PathBuf {
    match base_dir.parent() {
        Some(parent) => parent.join("tmp"),
        None => base_dir.join(".tmp"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stored_name_and_layout_match_contract() {
        let stored = new_stored_name("pdf").unwrap();
        assert!(is_valid_stored_name(&stored));
        assert!(!is_valid_stored_name("../../etc/passwd"));
        assert!(!is_valid_stored_name("notauuid.pdf"));

        let tmp_root = std::env::temp_dir().join(format!("moa_stor_test_{}", Uuid::new_v4()));
        std::fs::create_dir_all(&tmp_root).unwrap();
        let resolved = storage_path_for(&tmp_root, &stored).unwrap();
        assert!(resolved.starts_with(std::fs::canonicalize(&tmp_root).unwrap()));
        let _ = std::fs::remove_dir_all(&tmp_root);
    }
}
